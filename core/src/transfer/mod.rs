pub mod receiver;
pub mod sender;
pub mod state;
pub mod stream_io;

use crate::config::{AppConfig, ConfigStore, TransferRecord, TrustedPeer};
use crate::crypto::{build_tls_configs, compute_pin_proof, DeviceIdentity};
use crate::discovery::{DiscoveredPeer, DiscoveryConfig, DiscoveryEvent, DiscoveryService};
use crate::net_utils::NetworkHooks;
use crate::storage::{NativeStorageCommitter, StorageCommitter};
use crate::transfer::receiver::{ReceiverCallbacks, TransferServer};
#[cfg(unix)]
use crate::transfer::sender::deduplicate_send_sources;
use crate::transfer::sender::{
    collect_send_sources, send_transfer_with_id_and_cancel, ProgressReporter, SendSource,
};
use crate::transfer::stream_io::{connect_tls, read_control_msg, write_control_msg};
use anyhow::{anyhow, Result};
use linkjet_protocol::constants::{
    DISCOVERY_UDP_PORT, PAIR_MAX_ATTEMPTS, STREAM_ROLE_CONTROL, TRANSFER_TCP_PORT,
};
use linkjet_protocol::discovery::Platform;
use linkjet_protocol::transfer::ControlMsg;
use rand::RngCore;
use rustls::ClientConfig;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch, Notify};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum CoreEvent {
    PeerDiscovered(DiscoveredPeer),
    PeerLost(Uuid),
    PairingPinDisplay {
        session_id: Uuid,
        peer_name: String,
        pin: String,
    },
    PairingPinInputRequired {
        session_id: Uuid,
        peer_name: String,
        error_hint: Option<String>,
    },
    PairingCompleted(TrustedPeer),
    PairingFailed(String),
    Unpaired,
    DestinationNotConfigured,
    TransferStarted {
        transfer_id: String,
        total_bytes: u64,
        outgoing: bool,
    },
    TransferProgress {
        transfer_id: String,
        bytes_done: u64,
        total_bytes: u64,
        speed_bps: f64,
        outgoing: bool,
    },
    FileCommitted {
        file_name: String,
        final_path: String,
        outgoing: bool,
    },
    TransferCompleted {
        transfer_id: String,
        outgoing: bool,
    },
    TransferCancelled {
        transfer_id: String,
        outgoing: bool,
    },
    TransferError(String),
}

pub trait CoreEventSink: Send + Sync + 'static {
    fn on_event(&self, event: CoreEvent);
}

#[allow(dead_code)]
struct PendingOutgoingPair {
    peer: DiscoveredPeer,
    nonce_a: [u8; 16],
    nonce_b: [u8; 16],
    pin_tx: tokio::sync::oneshot::Sender<String>,
}

struct OutgoingJob {
    kind: OutgoingJobKind,
    enqueued_epoch: u64,
}

enum OutgoingJobKind {
    Paths(Vec<PathBuf>),
    #[cfg(unix)]
    Sources(Vec<SendSource>),
}

pub struct LinkJetEngine {
    rt: Runtime,
    identity: DeviceIdentity,
    cfg_store: ConfigStore,
    app_cfg: Arc<Mutex<AppConfig>>,
    client_tls: Arc<ClientConfig>,
    server_tls: Arc<rustls::ServerConfig>,
    committer: Arc<dyn StorageCommitter>,
    hooks: Arc<dyn NetworkHooks>,
    sink: Arc<dyn CoreEventSink>,
    discovery: Mutex<Option<DiscoveryService>>,
    server: Mutex<Option<TransferServer>>,
    pending_pairs: Arc<Mutex<HashMap<Uuid, PendingOutgoingPair>>>,
    cancelled_pairs: Arc<Mutex<HashSet<Uuid>>>,
    send_tx: mpsc::UnboundedSender<OutgoingJob>,
    active_outgoing_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
    cancel_epoch: Arc<AtomicU64>,
    peer_seen_notify: Arc<Notify>,
}

impl LinkJetEngine {
    pub fn new(
        data_dir: PathBuf,
        device_name: String,
        platform: Platform,
        hooks: Arc<dyn NetworkHooks>,
        custom_committer: Option<Arc<dyn StorageCommitter>>,
        sink: Arc<dyn CoreEventSink>,
    ) -> Result<Arc<Self>> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .build()?;

        let identity = DeviceIdentity::load_or_create(&data_dir)?;
        let cfg_store = ConfigStore::new(data_dir.clone());
        let app_cfg_val = cfg_store.load_or_init(&device_name, platform)?;
        let tls = build_tls_configs(&identity)?;
        let staging_dir = data_dir.join("staging");

        let default_committer: Arc<dyn StorageCommitter> = match custom_committer {
            Some(c) => c,
            None => Arc::new(NativeStorageCommitter::with_optional(
                app_cfg_val.save_dir.clone(),
                staging_dir,
            )),
        };

        let (send_tx, mut send_rx) = mpsc::unbounded_channel::<OutgoingJob>();

        let engine = Arc::new(Self {
            rt,
            identity,
            cfg_store,
            app_cfg: Arc::new(Mutex::new(app_cfg_val)),
            client_tls: tls.client,
            server_tls: tls.server,
            committer: default_committer,
            hooks,
            sink,
            discovery: Mutex::new(None),
            server: Mutex::new(None),
            pending_pairs: Arc::new(Mutex::new(HashMap::new())),
            cancelled_pairs: Arc::new(Mutex::new(HashSet::new())),
            send_tx,
            active_outgoing_cancel: Arc::new(Mutex::new(None)),
            cancel_epoch: Arc::new(AtomicU64::new(0)),
            peer_seen_notify: Arc::new(Notify::new()),
        });

        // FIFO sequential send worker
        let engine_weak = Arc::downgrade(&engine);
        engine.rt.spawn(async move {
            while let Some(job) = send_rx.recv().await {
                let Some(eng) = engine_weak.upgrade() else { break; };
                if job.enqueued_epoch < eng.cancel_epoch.load(Ordering::Acquire) {
                    continue;
                }
                if let Err(e) = eng.execute_send_job(job.kind).await {
                    eng.sink.on_event(CoreEvent::TransferError(e.to_string()));
                }
            }
        });

        Ok(engine)
    }

    pub fn start(self: &Arc<Self>) -> Result<()> {
        if self.server.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            && self.discovery.lock().unwrap_or_else(|e| e.into_inner()).is_some()
        {
            return Ok(());
        }

        let cfg_snapshot = self.app_cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let cb = Arc::new(EngineReceiverBridge {
            sink: self.sink.clone(),
        });

        let server = self.rt.block_on(TransferServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), TRANSFER_TCP_PORT),
            self.identity.clone(),
            self.server_tls.clone(),
            self.app_cfg.clone(),
            self.cfg_store.clone(),
            self.committer.clone(),
            self.hooks.clone(),
            cb,
        ))?;
        let tcp_port = server.local_addr().port();

        let disc_cfg = DiscoveryConfig {
            device_id: cfg_snapshot.device_id,
            device_name: cfg_snapshot.device_name,
            platform: cfg_snapshot.platform,
            tcp_port,
            cert_fingerprint: self.identity.fingerprint,
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DISCOVERY_UDP_PORT),
            extra_targets: vec![],
            probe_interval: Duration::from_millis(700),
        };
        let disc = match self
            .rt
            .block_on(DiscoveryService::start(disc_cfg, self.hooks.clone()))
        {
            Ok(d) => d,
            Err(e) => {
                self.rt.block_on(server.shutdown_and_wait());
                return Err(e);
            }
        };

        let mut rx = disc.subscribe();
        let sink = self.sink.clone();
        let peer_notify = self.peer_seen_notify.clone();
        self.rt.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(DiscoveryEvent::PeerSeen(p)) => {
                        peer_notify.notify_waiters();
                        sink.on_event(CoreEvent::PeerDiscovered(p));
                    }
                    Ok(DiscoveryEvent::PeerLost(id)) => {
                        sink.on_event(CoreEvent::PeerLost(id));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        *self.server.lock().unwrap_or_else(|e| e.into_inner()) = Some(server);
        *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) = Some(disc);

        Ok(())
    }

    pub fn stop(&self) {
        let _ = self.cancel_active_transfer();
        let disc = self.discovery.lock().unwrap_or_else(|e| e.into_inner()).take();
        let srv = self.server.lock().unwrap_or_else(|e| e.into_inner()).take();
        if tokio::runtime::Handle::try_current().is_ok() {
            if let Some(d) = disc {
                d.shutdown();
            }
            if let Some(s) = srv {
                s.shutdown();
            }
        } else {
            self.rt.block_on(async move {
                if let Some(d) = disc {
                    d.shutdown_and_wait().await;
                }
                if let Some(s) = srv {
                    s.shutdown_and_wait().await;
                }
            });
        }
    }

    pub fn trigger_discovery(&self) {
        if let Some(ref d) = *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) {
            d.trigger_probe();
        }
    }

    pub fn on_network_changed(&self) {
        if let Some(ref d) = *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) {
            d.on_network_changed();
        }
    }

    pub fn set_save_dir(&self, save_dir: Option<PathBuf>) -> Result<()> {
        {
            let mut cfg = self.app_cfg.lock().unwrap();
            cfg.save_dir = save_dir.clone();
            self.cfg_store.save(&cfg)?;
        }
        self.committer.update_save_dir(save_dir);
        Ok(())
    }

    pub fn set_use_subfolder(&self, enabled: bool) -> Result<()> {
        let mut cfg = self.app_cfg.lock().unwrap();
        cfg.use_linkjet_subfolder = enabled;
        self.cfg_store.save(&cfg)
    }

    pub fn get_config(&self) -> AppConfig {
        self.app_cfg.lock().unwrap().clone()
    }

    pub fn get_discovered_peers(&self) -> Vec<DiscoveredPeer> {
        self.discovery
            .lock()
            .unwrap()
            .as_ref()
            .map(|d| d.current_peers())
            .unwrap_or_default()
    }

    pub fn unpair(&self) -> Result<()> {
        let _ = self.cancel_active_transfer();
        {
            let mut pending = self.pending_pairs.lock().unwrap();
            pending.clear();
        }
        if let Some(ref srv) = *self.server.lock().unwrap() {
            srv.clear_pairing_state();
        }
        {
            let mut cfg = self.app_cfg.lock().unwrap();
            cfg.trusted_peer = None;
            self.cfg_store.save(&cfg)?;
        }
        self.sink.on_event(CoreEvent::Unpaired);
        Ok(())
    }

    pub fn cancel_pairing(&self, session_id: Uuid) {
        if let Ok(mut c) = self.cancelled_pairs.lock() {
            c.insert(session_id);
        }
        let removed = self.pending_pairs.lock().unwrap_or_else(|e| e.into_inner()).remove(&session_id);
        drop(removed);
    }

    pub fn clear_transfer_history(&self) -> Result<()> {
        let mut cfg = self.app_cfg.lock().unwrap_or_else(|e| e.into_inner());
        cfg.recent_transfers.clear();
        self.cfg_store.save(&cfg)
    }

    pub fn set_device_name(&self, name: String) -> Result<()> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("Device name cannot be empty"));
        }
        let clamped: String = trimmed.chars().take(64).collect();
        {
            let mut cfg = self.app_cfg.lock().unwrap_or_else(|e| e.into_inner());
            cfg.device_name = clamped.clone();
            self.cfg_store.save(&cfg)?;
        }
        if let Some(ref d) = *self.discovery.lock().unwrap_or_else(|e| e.into_inner()) {
            d.set_device_name(clamped);
        }
        Ok(())
    }

    pub fn get_paired_peer(&self) -> Option<TrustedPeer> {
        self.app_cfg.lock().unwrap().trusted_peer.clone()
    }

    pub fn is_listening(&self) -> bool {
        self.server.lock().unwrap().is_some()
    }

    pub fn start_pairing(&self, peer_id: Uuid) -> Result<()> {
        let peer = self
            .get_discovered_peers()
            .into_iter()
            .find(|p| p.device_id == peer_id)
            .ok_or_else(|| anyhow!("peer not currently discovered on LAN"))?;

        let cfg = self.get_config();
        let client_tls = self.client_tls.clone();
        let hooks = self.hooks.clone();
        let sink = self.sink.clone();
        let identity = self.identity.clone();
        let app_cfg = self.app_cfg.clone();
        let cfg_store = self.cfg_store.clone();
        let pending_pairs = self.pending_pairs.clone();
        let cancelled_pairs = self.cancelled_pairs.clone();

        self.rt.spawn(async move {
            let mut was_user_cancelled = false;
            let res: Result<()> = async {
                let addr = SocketAddr::new(peer.ip, peer.tcp_port);
                let (mut tls, fp) = tokio::time::timeout(
                    Duration::from_secs(15),
                    connect_tls(addr, client_tls, Some(peer.cert_fingerprint), false, hooks.as_ref()),
                )
                .await
                .map_err(|_| anyhow!("connection timed out while pairing"))??;
                tls.write_all(&[STREAM_ROLE_CONTROL]).await?;
                tls.flush().await?;

                let mut nonce_a = [0u8; 16];
                rand::thread_rng().fill_bytes(&mut nonce_a);
                write_control_msg(
                    &mut tls,
                    &ControlMsg::PairRequest(linkjet_protocol::pairing::PairRequest {
                        device_id: cfg.device_id,
                        device_name: cfg.device_name,
                        platform: cfg.platform,
                        nonce_a,
                    }),
                )
                .await?;

                let challenge = match tokio::time::timeout(
                    Duration::from_secs(15),
                    read_control_msg(&mut tls),
                )
                .await
                .map_err(|_| anyhow!("timed out waiting for pairing challenge"))??
                {
                    ControlMsg::PairChallenge(c) => c,
                    other => return Err(anyhow!("unexpected pair reply: {other:?}")),
                };

                struct PendingGuard {
                    map: Arc<Mutex<HashMap<Uuid, PendingOutgoingPair>>>,
                    cancelled: Arc<Mutex<HashSet<Uuid>>>,
                    session_id: Uuid,
                }
                impl Drop for PendingGuard {
                    fn drop(&mut self) {
                        if let Ok(mut g) = self.map.lock() {
                            g.remove(&self.session_id);
                        }
                        if let Ok(mut c) = self.cancelled.lock() {
                            c.remove(&self.session_id);
                        }
                    }
                }
                let _guard = PendingGuard {
                    map: pending_pairs.clone(),
                    cancelled: cancelled_pairs.clone(),
                    session_id: challenge.session_id,
                };

                let mut accepted = false;
                let mut error_hint: Option<String> = None;
                for attempt in 0..PAIR_MAX_ATTEMPTS {
                    let (pin_tx, pin_rx) = tokio::sync::oneshot::channel();
                    pending_pairs.lock().unwrap().insert(
                        challenge.session_id,
                        PendingOutgoingPair {
                            peer: peer.clone(),
                            nonce_a,
                            nonce_b: challenge.nonce_b,
                            pin_tx,
                        },
                    );
                    sink.on_event(CoreEvent::PairingPinInputRequired {
                        session_id: challenge.session_id,
                        peer_name: peer.device_name.clone(),
                        error_hint: error_hint.take(),
                    });

                    let pin_wait = tokio::time::timeout(Duration::from_secs(120), pin_rx)
                        .await
                        .map_err(|_| anyhow!("pairing PIN entry timed out"))?;
                    let pin = match pin_wait {
                        Ok(p) => p,
                        Err(_) => {
                            if cancelled_pairs
                                .lock()
                                .ok()
                                .is_some_and(|mut c| c.remove(&challenge.session_id))
                            {
                                was_user_cancelled = true;
                            }
                            return Err(anyhow!("Pairing cancelled"));
                        }
                    };

                    let proof = compute_pin_proof(
                        &pin,
                        &nonce_a,
                        &challenge.nonce_b,
                        &identity.fingerprint,
                        &fp,
                    );
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::PairVerify(linkjet_protocol::pairing::PairVerify {
                            session_id: challenge.session_id,
                            hmac_proof: proof,
                        }),
                    )
                    .await?;

                    match tokio::time::timeout(Duration::from_secs(15), read_control_msg(&mut tls))
                        .await
                        .map_err(|_| anyhow!("timed out waiting for pairing verification"))??
                    {
                        ControlMsg::PairResult(r) if r.accepted => {
                            let trusted = TrustedPeer {
                                device_id: peer.device_id,
                                device_name: peer.device_name.clone(),
                                platform: peer.platform,
                                cert_fingerprint: fp,
                            };
                            if let Ok(mut g) = app_cfg.lock() {
                                g.trusted_peer = Some(trusted.clone());
                                let _ = cfg_store.save(&g);
                            }
                            sink.on_event(CoreEvent::PairingCompleted(trusted));
                            accepted = true;
                            break;
                        }
                        ControlMsg::PairResult(r) => {
                            let msg = r.reason.unwrap_or_else(|| "PIN rejected".to_string());
                            if msg.contains("locked")
                                || msg.contains("Already paired")
                                || msg.contains("mismatch")
                                || msg.contains("No pairing")
                                || msg.contains("no active")
                            {
                                return Err(anyhow!(msg));
                            }
                            let left = PAIR_MAX_ATTEMPTS.saturating_sub(attempt + 1);
                            error_hint = Some(if left > 0 {
                                format!("{msg} ({left} tries left)")
                            } else {
                                msg
                            });
                        }
                        other => return Err(anyhow!("unexpected pair result: {other:?}")),
                    }
                }
                if !accepted {
                    return Err(anyhow!("PIN verification failed after maximum attempts"));
                }
                Ok(())
            }
            .await;

            if let Err(e) = res {
                if !was_user_cancelled {
                    sink.on_event(CoreEvent::PairingFailed(e.to_string()));
                }
            }
        });
        Ok(())
    }

    pub fn submit_pair_pin(&self, session_id: Uuid, pin: String) -> Result<()> {
        let pending = self
            .pending_pairs
            .lock()
            .unwrap()
            .remove(&session_id)
            .ok_or_else(|| anyhow!("no active pairing session for {session_id}"))?;
        pending
            .pin_tx
            .send(pin)
            .map_err(|_| anyhow!("pairing session already closed"))
    }

    pub fn send_paths(&self, paths: Vec<PathBuf>) -> Result<()> {
        let epoch = self.cancel_epoch.load(Ordering::Acquire);
        self.send_tx
            .send(OutgoingJob {
                kind: OutgoingJobKind::Paths(paths),
                enqueued_epoch: epoch,
            })
            .map_err(|_| anyhow!("send queue closed"))
    }

    #[cfg(unix)]
    pub fn send_sources(&self, sources: Vec<SendSource>) -> Result<()> {
        let epoch = self.cancel_epoch.load(Ordering::Acquire);
        self.send_tx
            .send(OutgoingJob {
                kind: OutgoingJobKind::Sources(sources),
                enqueued_epoch: epoch,
            })
            .map_err(|_| anyhow!("send queue closed"))
    }

    pub fn cancel_active_transfer(&self) -> bool {
        self.cancel_epoch.fetch_add(1, Ordering::AcqRel);
        let mut any = false;
        if let Some(ref tx) = *self.active_outgoing_cancel.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = tx.send(true);
            any = true;
        }
        let active_map = self
            .server
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.active_transfers_handle());
        if let Some(at) = active_map {
            let map = at.lock().unwrap_or_else(|e| e.into_inner());
            let cancelled_in = TransferServer::cancel_in_map(&map);
            any = any || cancelled_in;
        }
        any
    }

    async fn find_trusted_peer_online(
        &self,
        trusted: &TrustedPeer,
        mut cancel_rx: watch::Receiver<bool>,
        max_wait: Duration,
    ) -> Result<DiscoveredPeer> {
        let deadline = tokio::time::Instant::now() + max_wait;
        let mut last_probe = tokio::time::Instant::now() - Duration::from_secs(1);
        loop {
            if *cancel_rx.borrow() {
                return Err(anyhow!("Transfer cancelled by user"));
            }
            if let Some(found) = self.get_discovered_peers().into_iter().find(|p| {
                p.cert_fingerprint == trusted.cert_fingerprint || p.device_id == trusted.device_id
            }) {
                return Ok(found);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            if now.duration_since(last_probe) >= Duration::from_millis(750) {
                self.trigger_discovery();
                last_probe = now;
            }
            let notified = self.peer_seen_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let sleep_until = deadline.min(now + Duration::from_millis(250));
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        return Err(anyhow!("Transfer cancelled by user"));
                    }
                }
                _ = &mut notified => {}
                _ = tokio::time::sleep_until(sleep_until) => {}
            }
        }
        Err(anyhow!(
            "Paired device '{}' not reachable on LAN. Check that Hotspot or Wi-Fi is connected on both devices.",
            trusted.device_name
        ))
    }

    async fn execute_send_job(&self, job: OutgoingJobKind) -> Result<()> {
        let trusted = self
            .app_cfg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trusted_peer
            .clone()
            .ok_or_else(|| anyhow!("No paired device configured. Pair first."))?;

        let (cancel_tx, cancel_rx) = watch::channel(false);
        struct ActiveOutgoingGuard {
            slot: Arc<Mutex<Option<watch::Sender<bool>>>>,
        }
        impl Drop for ActiveOutgoingGuard {
            fn drop(&mut self) {
                if let Ok(mut g) = self.slot.lock() {
                    *g = None;
                }
            }
        }
        *self.active_outgoing_cancel.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel_tx);
        let _active_guard = ActiveOutgoingGuard {
            slot: self.active_outgoing_cancel.clone(),
        };

        self.trigger_discovery();
        let peer = match self
            .find_trusted_peer_online(&trusted, cancel_rx.clone(), Duration::from_secs(5))
            .await
        {
            Ok(p) => p,
            Err(e) => {
                if e.to_string().starts_with("Transfer cancelled") {
                    return Ok(());
                }
                return Err(e);
            }
        };
        let peer_addr = SocketAddr::new(peer.ip, peer.tcp_port);

        let sources = match job {
            OutgoingJobKind::Paths(paths) => tokio::task::spawn_blocking(move || collect_send_sources(&paths)).await??,
            #[cfg(unix)]
            OutgoingJobKind::Sources(s) => deduplicate_send_sources(s),
        };
        if sources.is_empty() {
            return Err(anyhow!("Selected folder contains no files"));
        }
        let file_count = sources.len();
        let mut total_bytes = 0u64;
        for s in &sources {
            match s {
                SendSource::FilePath { abs_path, .. } => {
                    total_bytes += std::fs::metadata(abs_path).map(|m| m.len()).unwrap_or(0);
                }
                #[cfg(unix)]
                SendSource::RawFd { size, .. } => {
                    total_bytes += *size;
                }
            }
        }
        let first_name = match &sources[0] {
            SendSource::FilePath { rel_path, .. } => rel_path.to_string_lossy().to_string(),
            #[cfg(unix)]
            SendSource::RawFd { rel_path, .. } => rel_path.to_string_lossy().to_string(),
        };
        let summary_name = if file_count > 1 {
            format!("{first_name} (+{} more)", file_count - 1)
        } else {
            first_name
        };

        let mut transfer_id = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut transfer_id);
        let tid_hex = hex::encode(transfer_id);

        let rep = Arc::new(EngineProgressBridge {
            sink: self.sink.clone(),
            highest_done: std::sync::atomic::AtomicU64::new(0),
        });
        self.sink.on_event(CoreEvent::TransferStarted {
            transfer_id: tid_hex.clone(),
            total_bytes,
            outgoing: true,
        });
        let send_res = send_transfer_with_id_and_cancel(
            transfer_id,
            peer_addr,
            trusted.cert_fingerprint,
            self.client_tls.clone(),
            self.hooks.clone(),
            sources,
            Some(rep),
            Some(cancel_rx),
        )
        .await;

        let tid = match send_res {
            Ok(id) => id,
            Err(e) => {
                let msg = e.to_string();
                if msg == "Transfer cancelled" || msg == "Transfer cancelled by user" || msg == "Transfer cancelled by peer" {
                    self.sink.on_event(CoreEvent::TransferCancelled {
                        transfer_id: tid_hex,
                        outgoing: true,
                    });
                    return Ok(());
                }
                return Err(e);
            }
        };

        let tid_hex = hex::encode(tid);
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        {
            let mut cfg = self.app_cfg.lock().unwrap();
            cfg.recent_transfers.insert(
                0,
                TransferRecord {
                    id: tid_hex.clone(),
                    file_name: summary_name.clone(),
                    total_bytes,
                    outgoing: true,
                    peer_name: trusted.device_name.clone(),
                    timestamp_unix: now_unix,
                    success: true,
                    destination_path: None,
                },
            );
            cfg.recent_transfers.truncate(30);
            let _ = self.cfg_store.save(&cfg);
        }

        self.sink.on_event(CoreEvent::TransferCompleted {
            transfer_id: tid_hex,
            outgoing: true,
        });
        Ok(())
    }
}

struct EngineReceiverBridge {
    sink: Arc<dyn CoreEventSink>,
}

impl ReceiverCallbacks for EngineReceiverBridge {
    fn on_pairing_pin(&self, session_id: Uuid, peer_name: String, pin: String) {
        self.sink.on_event(CoreEvent::PairingPinDisplay {
            session_id,
            peer_name,
            pin,
        });
    }

    fn on_pairing_failed(&self, reason: String) {
        self.sink.on_event(CoreEvent::PairingFailed(reason));
    }

    fn on_peer_paired(&self, peer: TrustedPeer) {
        self.sink.on_event(CoreEvent::PairingCompleted(peer));
    }

    fn on_destination_missing(&self) {
        self.sink.on_event(CoreEvent::DestinationNotConfigured);
    }

    fn on_transfer_started(&self, transfer_id: [u8; 16], total_bytes: u64) {
        self.sink.on_event(CoreEvent::TransferStarted {
            transfer_id: hex::encode(transfer_id),
            total_bytes,
            outgoing: false,
        });
    }

    fn on_transfer_progress(&self, transfer_id: [u8; 16], done: u64, total: u64, bps: f64) {
        self.sink.on_event(CoreEvent::TransferProgress {
            transfer_id: hex::encode(transfer_id),
            bytes_done: done,
            total_bytes: total,
            speed_bps: bps,
            outgoing: false,
        });
    }

    fn on_file_committed(&self, file_name: String, final_path: String) {
        self.sink.on_event(CoreEvent::FileCommitted {
            file_name,
            final_path,
            outgoing: false,
        });
    }

    fn on_transfer_complete(&self, transfer_id: [u8; 16]) {
        self.sink.on_event(CoreEvent::TransferCompleted {
            transfer_id: hex::encode(transfer_id),
            outgoing: false,
        });
    }

    fn on_transfer_cancelled(&self, transfer_id: [u8; 16]) {
        self.sink.on_event(CoreEvent::TransferCancelled {
            transfer_id: hex::encode(transfer_id),
            outgoing: false,
        });
    }

    fn on_transfer_error(&self, msg: String) {
        self.sink.on_event(CoreEvent::TransferError(msg));
    }
}

struct EngineProgressBridge {
    sink: Arc<dyn CoreEventSink>,
    highest_done: std::sync::atomic::AtomicU64,
}

impl ProgressReporter for EngineProgressBridge {
    fn on_progress(&self, transfer_id: [u8; 16], bytes_sent: u64, total_bytes: u64, bps: f64) {
        let prev = self
            .highest_done
            .fetch_max(bytes_sent, std::sync::atomic::Ordering::AcqRel);
        if bytes_sent < prev {
            return;
        }
        self.sink.on_event(CoreEvent::TransferProgress {
            transfer_id: hex::encode(transfer_id),
            bytes_done: bytes_sent,
            total_bytes,
            speed_bps: bps,
            outgoing: true,
        });
    }
}
