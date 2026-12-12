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
    probe_notify: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl DiscoveryService {
    pub async fn start(cfg: DiscoveryConfig, hooks: Arc<dyn NetworkHooks>) -> Result<Self> {
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        sock.set_broadcast(true)?;
        sock.set_nonblocking(true)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let _ = hooks.bind_socket_fd(sock.as_raw_fd());
        }
        sock.bind(&cfg.bind_addr.into())?;

        let std_sock: std::net::UdpSocket = sock.into();
        let udp = Arc::new(UdpSocket::from_std(std_sock)?);
        let local_addr = udp.local_addr()?;

        let peers: Arc<RwLock<HashMap<Uuid, DiscoveredPeer>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel(64);
        let probe_notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut tasks = Vec::with_capacity(2);

        // Receiver task
        {
            let udp = udp.clone();
            let cfg = cfg.clone();
            let peers = peers.clone();
            let events_tx = events_tx.clone();
            let mut shutdown = shutdown_rx.clone();

            tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; MAX_DISCOVERY_PACKET];
                loop {
                    if *shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() { break; }
                        },
                        res = udp.recv_from(&mut buf) => {
                            let Ok((len, src)) = res else { continue; };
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
                                let reply = DiscoveryBeacon {
                                    proto_ver: PROTOCOL_VERSION,
                                    device_id: cfg.device_id,
                                    device_name: cfg.device_name.clone(),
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
            let udp = udp.clone();
            let cfg = cfg.clone();
            let hooks = hooks.clone();
            let peers = peers.clone();
            let events_tx = events_tx.clone();
            let probe_notify = probe_notify.clone();
            let mut shutdown = shutdown_rx;

            tasks.push(tokio::spawn(async move {
                let mut ticker = tokio::time::interval(cfg.probe_interval);
                loop {
                    if *shutdown.borrow() {
                        break;
                    }
                    tokio::select! {
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() { break; }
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

                    let beacon = DiscoveryBeacon {
                        proto_ver: PROTOCOL_VERSION,
                        device_id: cfg.device_id,
                        device_name: cfg.device_name.clone(),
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
            probe_notify,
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
