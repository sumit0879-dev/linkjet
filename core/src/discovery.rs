use crate::net_utils::{enumerate_probe_ips, NetworkHooks};
use anyhow::Result;
use linkjet_protocol::constants::{DISCOVERY_UDP_PORT, MAX_DISCOVERY_PACKET, PROTOCOL_VERSION};
use linkjet_protocol::discovery::{decode_beacon, encode_beacon, DiscoveryBeacon, Platform};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::{broadcast, watch, Notify};
use tokio::task::JoinHandle;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct DiscoveryConfig {
    pub device_id: Uuid,
    pub device_name: String,
    pub platform: Platform,
    pub tcp_port: u16,
    pub cert_fingerprint: [u8; 32],
    pub bind_addr: SocketAddr,
    pub extra_targets: Vec<SocketAddr>,
    pub probe_interval: Duration,
}

#[derive(Debug, Clone)]
pub struct DiscoveredPeer {
    pub device_id: Uuid,
    pub device_name: String,
    pub platform: Platform,
    pub ip: IpAddr,
    pub tcp_port: u16,
    pub cert_fingerprint: [u8; 32],
    pub last_seen: Instant,
}

#[derive(Debug, Clone)]
pub enum DiscoveryEvent {
    PeerSeen(DiscoveredPeer),
    PeerLost(Uuid),
}

pub struct DiscoveryService {
    local_addr: SocketAddr,
    peers: Arc<RwLock<HashMap<Uuid, DiscoveredPeer>>>,
    events_tx: broadcast::Sender<DiscoveryEvent>,
    live_name: Arc<RwLock<String>>,
    probe_notify: Arc<Notify>,
    rebind_notify: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

fn create_bound_udp(bind_addr: SocketAddr, hooks: &dyn NetworkHooks) -> Result<UdpSocket> {
    let mut last_err = None;
    for attempt in 0..5 {
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        #[cfg(not(windows))]
        sock.set_reuse_address(true)?;
        sock.set_broadcast(true)?;
        sock.set_nonblocking(true)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let _ = hooks.bind_socket_fd(sock.as_raw_fd());
        }
        #[cfg(not(unix))]
        let _ = hooks;
        match sock.bind(&bind_addr.into()) {
            Ok(()) => {
                let std_sock: std::net::UdpSocket = sock.into();
                return Ok(UdpSocket::from_std(std_sock)?);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 4 => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::AddrInUse)).into())
}

impl DiscoveryService {
    pub async fn start(cfg: DiscoveryConfig, hooks: Arc<dyn NetworkHooks>) -> Result<Self> {
        let initial_udp = Arc::new(create_bound_udp(cfg.bind_addr, hooks.as_ref())?);
        let local_addr = initial_udp.local_addr()?;

        let peers: Arc<RwLock<HashMap<Uuid, DiscoveredPeer>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel(128);
        let live_name = Arc::new(RwLock::new(cfg.device_name.clone()));
        let probe_notify = Arc::new(Notify::new());
        let rebind_notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (sock_tx, mut sock_rx) = watch::channel(initial_udp);
        let mut tasks = Vec::with_capacity(2);

        // Receiver task
        {
            let cfg = cfg.clone();
            let peers = peers.clone();
            let events_tx = events_tx.clone();
            let live_name = live_name.clone();
            let mut shutdown = shutdown_rx.clone();

            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; MAX_DISCOVERY_PACKET];
                let mut udp = sock_rx.borrow().clone();
                loop {
                    if *shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() { break; }
                        },
                        changed = sock_rx.changed() => {
                            if changed.is_ok() {
                                udp = sock_rx.borrow().clone();
                            }
                        },
                        res = udp.recv_from(&mut buf) => {
                            let (len, src) = match res {
                                Ok(v) => v,
                                Err(_) => {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                    continue;
                                }
                            };
                            let Ok(beacon) = decode_beacon(&buf[..len]) else { continue; };
                            if beacon.device_id == cfg.device_id {
                                continue;
                            }

                            let peer = DiscoveredPeer {
                                device_id: beacon.device_id,
                                device_name: beacon.device_name.clone(),
                                platform: beacon.platform,
                                ip: src.ip(),
                                tcp_port: beacon.tcp_port,
                                cert_fingerprint: beacon.cert_fingerprint,
                                last_seen: Instant::now(),
                            };

                            let changed = if let Ok(mut map) = peers.write() {
                                let prev = map.get(&peer.device_id);
                                let is_new_or_changed = prev.map(|old| {
                                    old.ip != peer.ip
                                        || old.tcp_port != peer.tcp_port
                                        || old.device_name != peer.device_name
                                        || old.cert_fingerprint != peer.cert_fingerprint
                                }).unwrap_or(true);
                                map.insert(peer.device_id, peer.clone());
                                is_new_or_changed
                            } else {
                                true
                            };
                            if changed {
                                let _ = events_tx.send(DiscoveryEvent::PeerSeen(peer));
                            }

                            if beacon.reply_requested {
                                let cur_name = live_name
                                    .read()
                                    .map(|g| g.clone())
                                    .unwrap_or_else(|_| cfg.device_name.clone());
                                let reply = DiscoveryBeacon {
                                    proto_ver: PROTOCOL_VERSION,
                                    device_id: cfg.device_id,
                                    device_name: cur_name,
                                    platform: cfg.platform,
                                    tcp_port: cfg.tcp_port,
                                    cert_fingerprint: cfg.cert_fingerprint,
                                    reply_requested: false,
                                };
                                if let Ok(bytes) = encode_beacon(&reply) {
                                    let _ = udp.send_to(&bytes, src).await;
                                }
                            }
                        }
                    }
                }
            }));
        }

        // Prober + expiry task
        {
            let cfg = cfg.clone();
            let hooks = hooks.clone();
            let peers = peers.clone();
            let events_tx = events_tx.clone();
            let live_name = live_name.clone();
            let probe_notify = probe_notify.clone();
            let rebind_notify = rebind_notify.clone();
            let mut shutdown = shutdown_rx;

            tasks.push(tokio::spawn(async move {
                let mut ticker = tokio::time::interval(cfg.probe_interval);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut udp = sock_tx.borrow().clone();
                loop {
                    if *shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() { break; }
                        },
                        _ = rebind_notify.notified() => {
                            // Recreate socket so stale Android Network fwmark is cleared when switching Wi-Fi <-> Hotspot AP.
                            drop(udp);
                            if let Ok(fresh) = create_bound_udp(cfg.bind_addr, hooks.as_ref()) {
                                let arc_fresh = Arc::new(fresh);
                                let _ = sock_tx.send(arc_fresh.clone());
                                udp = arc_fresh;
                            } else {
                                udp = sock_tx.borrow().clone();
                            }
                        },
                        _ = probe_notify.notified() => {
                            #[cfg(unix)]
                            {
                                use std::os::unix::io::AsRawFd;
                                let _ = hooks.bind_socket_fd(udp.as_raw_fd());
                            }
                        },
                        _ = ticker.tick() => {},
                    }

                    let cur_name = live_name
                        .read()
                        .map(|g| g.clone())
                        .unwrap_or_else(|_| cfg.device_name.clone());
                    let beacon = DiscoveryBeacon {
                        proto_ver: PROTOCOL_VERSION,
                        device_id: cfg.device_id,
                        device_name: cur_name,
                        platform: cfg.platform,
                        tcp_port: cfg.tcp_port,
                        cert_fingerprint: cfg.cert_fingerprint,
                        reply_requested: true,
                    };

                    if let Ok(bytes) = encode_beacon(&beacon) {
                        for addr in &cfg.extra_targets {
                            let _ = udp.send_to(&bytes, addr).await;
                        }
                        if cfg.extra_targets.is_empty() || cfg.bind_addr.port() == DISCOVERY_UDP_PORT {
                            for ip in enumerate_probe_ips(hooks.as_ref()) {
                                let dst = SocketAddr::new(IpAddr::V4(ip), DISCOVERY_UDP_PORT);
                                let _ = udp.send_to(&bytes, dst).await;
                            }
                        }
                    }

                    // Expire stale peers after 8 seconds
                    let mut expired = Vec::new();
                    if let Ok(mut map) = peers.write() {
                        let now = Instant::now();
                        map.retain(|id, p| {
                            if now.duration_since(p.last_seen) > Duration::from_secs(8) {
                                expired.push(*id);
                                false
                            } else {
                                true
                            }
                        });
                    }
                    for id in expired {
                        let _ = events_tx.send(DiscoveryEvent::PeerLost(id));
                    }
                }
            }));
        }

        probe_notify.notify_one();

        Ok(Self {
            local_addr,
            peers,
            events_tx,
            live_name,
            probe_notify,
            rebind_notify,
            shutdown_tx,
            tasks,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn trigger_probe(&self) {
        self.probe_notify.notify_one();
    }

    pub fn on_network_changed(&self) {
        self.rebind_notify.notify_one();
    }

    pub fn set_device_name(&self, name: String) {
        if let Ok(mut g) = self.live_name.write() {
            *g = name;
        }
        self.probe_notify.notify_one();
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DiscoveryEvent> {
        self.events_tx.subscribe()
    }

    pub fn current_peers(&self) -> Vec<DiscoveredPeer> {
        self.peers
            .read()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        for t in &self.tasks {
            t.abort();
        }
    }

    pub async fn shutdown_and_wait(self) {
        let _ = self.shutdown_tx.send(true);
        for t in self.tasks {
            t.abort();
            let _ = t.await;
        }
    }
}
