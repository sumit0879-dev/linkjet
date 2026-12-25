use linkjet_protocol::constants::{
    PACER_MAX_HEADROOM, PACER_MIN_HEADROOM, PACER_TARGET_HEADROOM, RTT_INFLATION_THRESHOLD_MS,
};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MIN_PACER_BPS: f64 = 5_000_000.0; // 5 MB/s floor

#[derive(Debug)]
struct PacerInner {
    estimated_capacity_bps: f64,
    headroom: f64,
    tokens: f64,
    last_refill: Instant,
    baseline_rtt: Option<Duration>,
    window_bytes: u64,
    window_start: Instant,
}

pub struct BandwidthPacer {
    inner: Mutex<PacerInner>,
}

impl BandwidthPacer {
    pub fn new(initial_capacity_bps: f64) -> Self {
        let cap = initial_capacity_bps.max(MIN_PACER_BPS);
        let target = (cap * PACER_TARGET_HEADROOM).max(MIN_PACER_BPS);
        let now = Instant::now();
        Self {
            inner: Mutex::new(PacerInner {
                estimated_capacity_bps: cap,
                headroom: PACER_TARGET_HEADROOM,
                tokens: target * 0.1, // 100ms burst allowance
                last_refill: now,
                baseline_rtt: None,
                window_bytes: 0,
                window_start: now,
            }),
        }
    }

    pub fn current_target_bps(&self) -> f64 {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.estimated_capacity_bps * g.headroom).max(MIN_PACER_BPS)
    }

    pub fn record_rtt(&self, rtt: Duration) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let baseline = match g.baseline_rtt {
            Some(b) if rtt < b => {
                g.baseline_rtt = Some(rtt);
                rtt
            }
            Some(b) => b,
            None => {
                g.baseline_rtt = Some(rtt);
                rtt
            }
        };

        let inflation = rtt.saturating_sub(baseline);
        if inflation > Duration::from_millis(RTT_INFLATION_THRESHOLD_MS) {
            g.headroom = (g.headroom * 0.85).max(PACER_MIN_HEADROOM);
            g.estimated_capacity_bps = (g.estimated_capacity_bps * 0.90).max(MIN_PACER_BPS);
        } else if inflation <= Duration::from_millis(5) {
            g.headroom = (g.headroom + 0.02).min(PACER_MAX_HEADROOM);
        }
    }

    pub fn record_observed_bytes(&self, bytes: u64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.window_bytes = g.window_bytes.saturating_add(bytes);
        let elapsed = g.window_start.elapsed();
        if elapsed >= Duration::from_millis(250) {
            let observed_bps = (g.window_bytes as f64) / elapsed.as_secs_f64();
            if observed_bps > g.estimated_capacity_bps * 0.70 {
                // Probe slightly above observed throughput so pacer doesn't clamp itself down.
                let updated = g.estimated_capacity_bps * 0.7 + (observed_bps * 1.15) * 0.3;
                g.estimated_capacity_bps = updated.max(MIN_PACER_BPS);
            }
            g.window_bytes = 0;
            g.window_start = Instant::now();
        }
    }

    pub async fn acquire(&self, bytes: usize) {
        let mut remaining = bytes as f64;
        while remaining > 0.0 {
            let wait_dur = {
                let mut g = self.inner.lock().unwrap();
                let now = Instant::now();
                let dt = now.duration_since(g.last_refill).as_secs_f64();
                g.last_refill = now;

                let rate = (g.estimated_capacity_bps * g.headroom).max(MIN_PACER_BPS);
                let max_burst = rate * 0.20; // 200ms max burst
                g.tokens = (g.tokens + dt * rate).min(max_burst);

                if g.tokens >= remaining {
                    g.tokens -= remaining;
                    remaining = 0.0;
                    None
                } else {
                    if g.tokens > 0.0 {
                        remaining -= g.tokens;
                        g.tokens = 0.0;
                    }
                    let deficit_secs = (remaining / rate).min(0.05);
                    Some(Duration::from_secs_f64(deficit_secs.max(0.001)))
                }
            };

            if let Some(d) = wait_dur {
                tokio::time::sleep(d).await;
            }
        }
    }
}
