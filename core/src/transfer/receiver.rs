use crate::config::{AppConfig, ConfigStore, TransferRecord, TrustedPeer};
use crate::crypto::{generate_pin, sha256_fingerprint, DeviceIdentity, GlobalPairingGate};
use crate::net_utils::{configure_socket, DefaultNetworkHooks, NetworkHooks};
use crate::storage::{sanitize_rel_path, StorageCommitter};
use crate::transfer::state::{StagedFileHandle, TransferStateStore};
use crate::transfer::stream_io::{pwrite_all, write_control_msg, ControlFrameReader};
use anyhow::{anyhow, Result};
use linkjet_protocol::constants::{
    CHUNK_SIZE, IO_SLICE_SIZE, STREAM_ROLE_CONTROL, STREAM_ROLE_DATA,
};
use linkjet_protocol::pairing::{PairChallenge, PairResult};
use linkjet_protocol::transfer::{
    decode_chunk_header, ChunkHeader, ControlMsg, FileMeta, FileResumeState, RejectReason,
    TransferAccept,
};
use rand::RngCore;
use rustls::ServerConfig;
use socket2::SockRef;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;
use tokio_rustls::server::TlsStream as ServerTlsStream;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

pub trait ReceiverCallbacks: Send + Sync + 'static {
    fn on_pairing_pin(&self, session_id: Uuid, peer_name: String, pin: String);
    fn on_pairing_failed(&self, _reason: String) {}
    fn on_peer_paired(&self, peer: TrustedPeer);
    fn on_destination_missing(&self);
    fn on_transfer_started(&self, _transfer_id: [u8; 16], _total_bytes: u64) {}
    fn on_transfer_progress(&self, transfer_id: [u8; 16], done: u64, total: u64, bps: f64);
    fn on_file_committed(&self, file_name: String, final_path: String);
    fn on_transfer_complete(&self, transfer_id: [u8; 16]);
    fn on_transfer_cancelled(&self, transfer_id: [u8; 16]);
    fn on_transfer_error(&self, _msg: String) {}
}

struct ActiveFileEntry {
    meta: FileMeta,
    sanitized_rel: PathBuf,
    part_file: Mutex<Option<Arc<File>>>,
    part_path: PathBuf,
    state: Mutex<StagedFileHandle>,
    dirty_chunks: Mutex<u32>,
    completed_chunks: AtomicU64,
    committed: AtomicBool,
    all_chunks_done: Notify,
}

pub(crate) struct ActiveIncomingTransfer {
    transfer_id: [u8; 16],
    total_bytes: u64,
    bytes_received: AtomicU64,
    highest_bytes_received: AtomicU64,
    session_bytes_received: AtomicU64,
    started_at: Instant,
    files: HashMap<u32, Arc<ActiveFileEntry>>,
    committed_count: AtomicU64,
    cancel_tx: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    failed_reason: Mutex<Option<String>>,
    terminal_emitted: AtomicBool,
}

impl ActiveIncomingTransfer {
    fn set_failed(&self, reason: String) {
        if let Ok(mut g) = self.failed_reason.lock() {
            if g.is_none() {
                *g = Some(reason);
            }
        }
        let _ = self.cancel_tx.send(true);
        for entry in self.files.values() {
            entry.all_chunks_done.notify_waiters();
        }
    }

    fn take_failed_reason(&self) -> Option<String> {
        self.failed_reason.lock().ok().and_then(|g| g.clone())
    }

    fn emit_complete_once(&self, cb: &dyn ReceiverCallbacks) {
        if !self.terminal_emitted.swap(true, Ordering::AcqRel) {
            cb.on_transfer_complete(self.transfer_id);
        }
    }

    fn emit_cancelled_once(&self, cb: &dyn ReceiverCallbacks) {
        if !self.terminal_emitted.swap(true, Ordering::AcqRel) {
            cb.on_transfer_cancelled(self.transfer_id);
        }
    }

    fn emit_error_once(&self, cb: &dyn ReceiverCallbacks, msg: String) {
        if !self.terminal_emitted.swap(true, Ordering::AcqRel) {
            cb.on_transfer_error(msg);
        }
    }

    fn cleanup_uncommitted_staging(&self) {
        let mut to_remove = Vec::new();
        for entry in self.files.values() {
            if entry.committed.load(Ordering::Acquire) {
                continue;
            }
            *entry.part_file.lock().unwrap_or_else(|e| e.into_inner()) = None;
            to_remove.push(entry.part_path.clone());
            to_remove.push(entry.part_path.with_extension("linkjet-state"));
            entry.all_chunks_done.notify_waiters();
        }
        for path in to_remove {
            // Brief retry handles Windows async spawn_blocking write handle release.
            for attempt in 0..5 {
                match std::fs::remove_file(&path) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(_) if attempt < 4 => std::thread::sleep(Duration::from_millis(25)),
                    Err(_) => break,
                }
            }
        }
    }
}

pub struct TransferServer {
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    accept_task: Option<JoinHandle<()>>,
    active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
    pairing_gate: Arc<GlobalPairingGate>,
}

impl TransferServer {
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        bind_addr: SocketAddr,
        identity: DeviceIdentity,
        server_cfg: Arc<ServerConfig>,
        app_cfg: Arc<Mutex<AppConfig>>,
        cfg_store: ConfigStore,
        committer: Arc<dyn StorageCommitter>,
        hooks: Arc<dyn NetworkHooks>,
        callbacks: Arc<dyn ReceiverCallbacks>,
    ) -> Result<Self> {
        let mut bound_listener = None;
        let mut last_bind_err = None;
        for attempt in 0..5 {
            let socket = if bind_addr.is_ipv4() {
                TcpSocket::new_v4()?
            } else {
                TcpSocket::new_v6()?
            };
            #[cfg(not(windows))]
            socket.set_reuseaddr(true)?;
            {
                // Passive wildcard listener MUST stay unbound to a specific Wi-Fi Network
                // so incoming connections work across Hotspot AP & Wi-Fi network changes.
                let sock_ref = SockRef::from(&socket);
                configure_socket(&sock_ref, false, &DefaultNetworkHooks)?;
            }
            match socket.bind(bind_addr) {
                Ok(()) => {
                    bound_listener = Some(socket.listen(64)?);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 4 => {
                    last_bind_err = Some(e);
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let listener = bound_listener
            .ok_or_else(|| last_bind_err.unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::AddrInUse)))?;
        let local_addr = listener.local_addr()?;

        let acceptor = TlsAcceptor::from(server_cfg);
        let active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pairing_gate = Arc::new(GlobalPairingGate::new());
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let active_cl = active_transfers.clone();
        let gate_cl = pairing_gate.clone();
        let accept_task = tokio::spawn(async move {
            loop {
                if *shutdown_rx.borrow() {
                    break;
                }
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() { break; }
                    },
                    res = listener.accept() => {
                        let Ok((tcp, _peer_addr)) = res else {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        };
                        let acceptor = acceptor.clone();
                        let identity = identity.clone();
                        let app_cfg = app_cfg.clone();
                        let cfg_store = cfg_store.clone();
                        let committer = committer.clone();
                        let hooks = hooks.clone();
                        let callbacks = callbacks.clone();
                        let active_transfers = active_cl.clone();
                        let pairing_gate = gate_cl.clone();

                        tokio::spawn(async move {
                            if let Err(e) = handle_connection(
                                tcp,
                                acceptor,
                                identity,
                                app_cfg,
                                cfg_store,
                                committer,
                                hooks,
                                callbacks.clone(),
                                active_transfers,
                                pairing_gate,
                            )
                            .await
                            {
                                tracing::error!("receiver connection error: {e:?}");
                            }
                        });
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            shutdown_tx,
            accept_task: Some(accept_task),
            active_transfers,
            pairing_gate,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub(crate) fn clear_pairing_state(&self) {
        self.pairing_gate.clear_active_session();
    }

    pub(crate) fn active_transfers_handle(
        &self,
    ) -> Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>> {
        self.active_transfers.clone()
    }

    pub(crate) fn cancel_in_map(
        map: &HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>,
    ) -> bool {
        let mut any = false;
        for tr in map.values() {
            any = true;
            let _ = tr.cancel_tx.send(true);
            for entry in tr.files.values() {
                entry.all_chunks_done.notify_waiters();
            }
        }
        any
    }

    pub async fn cancel_active(&self) -> bool {
        let map = self.active_transfers.lock().unwrap();
        Self::cancel_in_map(&map)
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(ref t) = self.accept_task {
            t.abort();
        }
    }

    pub async fn shutdown_and_wait(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(t) = self.accept_task.take() {
            t.abort();
            let _ = t.await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    identity: DeviceIdentity,
    app_cfg: Arc<Mutex<AppConfig>>,
    cfg_store: ConfigStore,
    committer: Arc<dyn StorageCommitter>,
    hooks: Arc<dyn NetworkHooks>,
    callbacks: Arc<dyn ReceiverCallbacks>,
    active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
    pairing_gate: Arc<GlobalPairingGate>,
) -> Result<()> {
    let _ = hooks;
    let mut tls = tokio::time::timeout(Duration::from_secs(15), acceptor.accept(tcp))
        .await
        .map_err(|_| anyhow!("TLS accept handshake timed out"))??;
    let peer_fp = {
        let certs = tls
            .get_ref()
            .1
            .peer_certificates()
            .ok_or_else(|| anyhow!("peer certificate missing"))?;
        let first_cert = certs
            .first()
            .ok_or_else(|| anyhow!("peer certificate chain empty"))?;
        sha256_fingerprint(first_cert.as_ref())
    };

    let mut role = [0u8; 1];
    tokio::time::timeout(Duration::from_secs(15), tls.read_exact(&mut role))
        .await
        .map_err(|_| anyhow!("stream role preamble timed out"))??;

    match role[0] {
        STREAM_ROLE_CONTROL => {
            handle_control_stream(
                tls,
                peer_fp,
                identity,
                app_cfg,
                cfg_store,
                committer,
                callbacks,
                active_transfers,
                pairing_gate,
            )
            .await
        }
        STREAM_ROLE_DATA => {
            let tcp_ref = tls.get_ref().0;
            let sock_ref = socket2::SockRef::from(tcp_ref);
            let _ = sock_ref.set_tos(linkjet_protocol::constants::DSCP_CS1_TOS);
            let _ = hooks;

            if !is_peer_trusted(&app_cfg, &peer_fp) {
                return Err(anyhow!("untrusted peer attempted data stream"));
            }

            handle_data_stream(tls, active_transfers, callbacks).await
        }
        other => Err(anyhow!("unknown stream preamble 0x{other:02x}")),
    }
}

fn is_peer_trusted(app_cfg: &Mutex<AppConfig>, fp: &[u8; 32]) -> bool {
    app_cfg
        .lock()
        .ok()
        .and_then(|c| c.trusted_peer.as_ref().map(|p| &p.cert_fingerprint == fp))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
async fn handle_control_stream(
    mut tls: ServerTlsStream<TcpStream>,
    peer_fp: [u8; 32],
    identity: DeviceIdentity,
    app_cfg: Arc<Mutex<AppConfig>>,
    cfg_store: ConfigStore,
    committer: Arc<dyn StorageCommitter>,
    callbacks: Arc<dyn ReceiverCallbacks>,
    active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
    pairing_gate: Arc<GlobalPairingGate>,
) -> Result<()> {
    let mut pending_peer_meta: Option<(Uuid, String, linkjet_protocol::discovery::Platform)> = None;
    struct TransferDropGuard {
        tr: Option<Arc<ActiveIncomingTransfer>>,
        active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
        callbacks: Arc<dyn ReceiverCallbacks>,
    }
    impl Drop for TransferDropGuard {
        fn drop(&mut self) {
            if let Some(tr) = self.tr.take() {
                if let Ok(mut map) = self.active_transfers.lock() {
                    map.remove(&tr.transfer_id);
                }
                if !tr.terminal_emitted.load(Ordering::Acquire) {
                    let _ = tr.cancel_tx.send(true);
                    tr.cleanup_uncommitted_staging();
                    if let Some(reason) = tr.take_failed_reason() {
                        tr.emit_error_once(&*self.callbacks, reason);
                    } else {
                        tr.emit_error_once(
                            &*self.callbacks,
                            "Sender disconnected before transfer completed".to_string(),
                        );
                    }
                }
            }
        }
    }
    let mut transfer_guard = TransferDropGuard {
        tr: None,
        active_transfers: active_transfers.clone(),
        callbacks: callbacks.clone(),
    };
    let mut frame_reader = ControlFrameReader::new();
    let mut queued_trailers: VecDeque<(u32, [u8; 32])> = VecDeque::new();

    loop {
        let msg = if let Some(ref tr) = transfer_guard.tr {
            let mut cancel_rx = tr.cancel_rx.clone();
            if *cancel_rx.borrow() {
                if let Some(reason) = tr.take_failed_reason() {
                    let _ = write_control_msg(
                        &mut tls,
                        &ControlMsg::TransferFailed {
                            transfer_id: tr.transfer_id,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                    tr.cleanup_uncommitted_staging();
                    tr.emit_error_once(&*callbacks, reason);
                } else {
                    let _ = write_control_msg(
                        &mut tls,
                        &ControlMsg::TransferCancelled {
                            transfer_id: tr.transfer_id,
                        },
                    )
                    .await;
                    tr.cleanup_uncommitted_staging();
                    tr.emit_cancelled_once(&*callbacks);
                }
                break;
            }
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        if let Some(reason) = tr.take_failed_reason() {
                            let _ = write_control_msg(
                                &mut tls,
                                &ControlMsg::TransferFailed {
                                    transfer_id: tr.transfer_id,
                                    reason: reason.clone(),
                                },
                            )
                            .await;
                            tr.cleanup_uncommitted_staging();
                            tr.emit_error_once(&*callbacks, reason);
                        } else {
                            let _ = write_control_msg(
                                &mut tls,
                                &ControlMsg::TransferCancelled {
                                    transfer_id: tr.transfer_id,
                                },
                            ).await;
                            tr.cleanup_uncommitted_staging();
                            tr.emit_cancelled_once(&*callbacks);
                        }
                        break;
                    }
                    continue;
                }
                res = tokio::time::timeout(Duration::from_secs(30), frame_reader.next_msg(&mut tls)) => {
                    match res {
                        Ok(Ok(m)) => m,
                        Ok(Err(_)) => break,
                        Err(_) => {
                            tr.set_failed("Connection timed out (peer unreachable)".to_string());
                            continue;
                        }
                    }
                }
            }
        } else {
            match tokio::time::timeout(Duration::from_secs(240), frame_reader.next_msg(&mut tls)).await {
                Ok(Ok(m)) => m,
                _ => break,
            }
        };

        match msg {
            ControlMsg::Ping(ts) => {
                write_control_msg(&mut tls, &ControlMsg::Pong(ts)).await?;
            }
            ControlMsg::PairRequest(req) => {
                // If already paired with a different device/reinstall, still require 4-digit PIN
                // and display replacement context so the user stays in control without lockouts.
                let replacing_old = app_cfg
                    .lock()
                    .ok()
                    .and_then(|cfg| {
                        cfg.trusted_peer.as_ref().and_then(|e| {
                            if e.cert_fingerprint != peer_fp {
                                Some(e.device_name.clone())
                            } else {
                                None
                            }
                        })
                    });

                let pin = generate_pin();
                let mut nonce_b = [0u8; 16];
                rand::thread_rng().fill_bytes(&mut nonce_b);

                let session_id = match pairing_gate.start_session(
                    pin.clone(),
                    req.nonce_a,
                    nonce_b,
                    peer_fp,
                    identity.fingerprint,
                ) {
                    Ok(sid) => sid,
                    Err(e) => {
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::PairResult(PairResult {
                                accepted: false,
                                reason: Some(e.to_string()),
                            }),
                        )
                        .await?;
                        break;
                    }
                };

                let display_name = match replacing_old {
                    Some(old) => format!("{} (Replaces {})", req.device_name, old),
                    None => req.device_name.clone(),
                };
                callbacks.on_pairing_pin(session_id, display_name, pin);
                pending_peer_meta = Some((req.device_id, req.device_name, req.platform));
                write_control_msg(
                    &mut tls,
                    &ControlMsg::PairChallenge(PairChallenge {
                        session_id,
                        nonce_b,
                    }),
                )
                .await?;
            }
            ControlMsg::PairVerify(verify) => {
                let Some((dev_id, ref dev_name, platform)) = pending_peer_meta else {
                    callbacks.on_pairing_failed("No pairing request in progress".to_string());
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::PairResult(PairResult {
                            accepted: false,
                            reason: Some("No pairing request in progress".to_string()),
                        }),
                    )
                    .await?;
                    break;
                };

                match pairing_gate.verify_session(verify.session_id, &verify.hmac_proof) {
                    Ok(true) => {
                        let trusted = TrustedPeer {
                            device_id: dev_id,
                            device_name: dev_name.clone(),
                            platform,
                            cert_fingerprint: peer_fp,
                        };
                        if let Ok(mut cfg) = app_cfg.lock() {
                            cfg.trusted_peer = Some(trusted.clone());
                            let _ = cfg_store.save(&cfg);
                        }
                        pending_peer_meta = None;
                        callbacks.on_peer_paired(trusted);
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::PairResult(PairResult {
                                accepted: true,
                                reason: None,
                            }),
                        )
                        .await?;
                        break;
                    }
                    Ok(false) => {
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::PairResult(PairResult {
                                accepted: false,
                                reason: Some("Invalid 4-digit PIN".to_string()),
                            }),
                        )
                        .await?;
                    }
                    Err(e) => {
                        let reason = e.to_string();
                        pending_peer_meta = None;
                        callbacks.on_pairing_failed(reason.clone());
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::PairResult(PairResult {
                                accepted: false,
                                reason: Some(reason),
                            }),
                        )
                        .await?;
                        break;
                    }
                }
            }
            ControlMsg::TransferCancelled { transfer_id } => {
                if let Some(ref tr) = transfer_guard.tr {
                    if tr.transfer_id == transfer_id {
                        let _ = tr.cancel_tx.send(true);
                        tr.cleanup_uncommitted_staging();
                        tr.emit_cancelled_once(&*callbacks);
                        break;
                    }
                }
            }
            ControlMsg::TransferOffer(offer) => {
                if !is_peer_trusted(&app_cfg, &peer_fp) {
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::TransferRejected {
                            transfer_id: offer.transfer_id,
                            reason: RejectReason::UntrustedPeer,
                        },
                    )
                    .await?;
                    break;
                }

                let committer_check = committer.clone();
                let dest_ok = tokio::task::spawn_blocking(move || committer_check.is_configured())
                    .await
                    .unwrap_or(false);
                if !dest_ok {
                    callbacks.on_destination_missing();
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::TransferRejected {
                            transfer_id: offer.transfer_id,
                            reason: RejectReason::DestinationNotConfigured,
                        },
                    )
                    .await?;
                    break;
                }
                let staging_dir = committer.staging_dir();

                let mut validated_files = Vec::with_capacity(offer.files.len());
                let mut seen_rel = HashSet::with_capacity(offer.files.len());
                for fmeta in &offer.files {
                    if fmeta.chunk_size == 0
                        || fmeta.chunk_size as usize > CHUNK_SIZE
                        || fmeta.total_chunks as u64 != fmeta.size.div_ceil(fmeta.chunk_size as u64)
                    {
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::TransferRejected {
                                transfer_id: offer.transfer_id,
                                reason: RejectReason::ProtocolError(
                                    "invalid chunk metadata".to_string(),
                                ),
                            },
                        )
                        .await?;
                        return Ok(());
                    }
                    let sanitized = match sanitize_rel_path(&fmeta.rel_path) {
                        Ok(p) => p,
                        Err(e) => {
                            write_control_msg(
                                &mut tls,
                                &ControlMsg::TransferRejected {
                                    transfer_id: offer.transfer_id,
                                    reason: RejectReason::ProtocolError(e.to_string()),
                                },
                            )
                            .await?;
                            return Ok(());
                        }
                    };
                    if !seen_rel.insert(sanitized.to_string_lossy().to_ascii_lowercase()) {
                        write_control_msg(
                            &mut tls,
                            &ControlMsg::TransferRejected {
                                transfer_id: offer.transfer_id,
                                reason: RejectReason::ProtocolError(format!(
                                    "duplicate relative path in offer: {}",
                                    fmeta.rel_path
                                )),
                            },
                        )
                        .await?;
                        return Ok(());
                    }
                    validated_files.push((fmeta.clone(), sanitized));
                }

                let prep_res = tokio::task::spawn_blocking(move || -> Result<(HashMap<u32, Arc<ActiveFileEntry>>, Vec<FileResumeState>, u64)> {
                    let state_store = TransferStateStore::new(staging_dir);
                    let mut files_map = HashMap::with_capacity(validated_files.len());
                    let mut resume_states = Vec::with_capacity(validated_files.len());
                    let mut pre_done_bytes = 0u64;

                    for (fmeta, sanitized) in validated_files {
                        let handle = state_store.open_or_resume(
                            fmeta.file_id,
                            &fmeta.rel_path,
                            fmeta.size,
                            fmeta.total_chunks,
                            fmeta.quick_hash,
                        )?;
                        let rs = handle.resume_state();
                        let mut done_chunks = 0u64;
                        for c in 0..fmeta.total_chunks {
                            if rs.is_completed(c) {
                                done_chunks += 1;
                                let chunk_len = if c + 1 == fmeta.total_chunks {
                                    fmeta.size - (c as u64 * fmeta.chunk_size as u64)
                                } else {
                                    fmeta.chunk_size as u64
                                };
                                pre_done_bytes += chunk_len;
                            }
                        }

                        let part_path = handle.part_path().to_path_buf();
                        let part_file = Arc::new(
                            OpenOptions::new()
                                .read(true)
                                .write(true)
                                .open(&part_path)?,
                        );

                        files_map.insert(
                            fmeta.file_id,
                            Arc::new(ActiveFileEntry {
                                meta: fmeta,
                                sanitized_rel: sanitized,
                                part_file: Mutex::new(Some(part_file)),
                                part_path,
                                state: Mutex::new(handle),
                                dirty_chunks: Mutex::new(0),
                                completed_chunks: AtomicU64::new(done_chunks),
                                committed: AtomicBool::new(false),
                                all_chunks_done: Notify::new(),
                            }),
                        );
                        resume_states.push(rs);
                    }
                    Ok((files_map, resume_states, pre_done_bytes))
                })
                .await??;

                let (files_map, resume_states, pre_done_bytes) = prep_res;

                let (cancel_tx, cancel_rx) = watch::channel(false);
                let transfer = Arc::new(ActiveIncomingTransfer {
                    transfer_id: offer.transfer_id,
                    total_bytes: offer.total_bytes,
                    bytes_received: AtomicU64::new(pre_done_bytes),
                    highest_bytes_received: AtomicU64::new(pre_done_bytes),
                    session_bytes_received: AtomicU64::new(0),
                    started_at: Instant::now(),
                    files: files_map,
                    committed_count: AtomicU64::new(0),
                    cancel_tx,
                    cancel_rx,
                    failed_reason: Mutex::new(None),
                    terminal_emitted: AtomicBool::new(false),
                });
                active_transfers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(offer.transfer_id, transfer.clone());
                transfer_guard.tr = Some(transfer);
                callbacks.on_transfer_started(offer.transfer_id, offer.total_bytes);

                write_control_msg(
                    &mut tls,
                    &ControlMsg::TransferAccept(TransferAccept {
                        transfer_id: offer.transfer_id,
                        resume_states,
                    }),
                )
                .await?;
            }
            ControlMsg::FileTrailer {
                transfer_id,
                file_id,
                full_blake3,
            } => {
                let Some(tr) = transfer_guard.tr.clone() else {
                    continue;
                };
                if tr.transfer_id != transfer_id {
                    continue;
                }
                queued_trailers.push_back((file_id, full_blake3));

                while let Some((cur_fid, cur_hash)) = queued_trailers.pop_front() {
                    let Some(entry) = tr.files.get(&cur_fid).cloned() else {
                        continue;
                    };

                    tracing::info!("receiver: FileTrailer received for file_id={cur_fid}");
                    let mut cancel_rx = tr.cancel_rx.clone();
                    loop {
                        let notified = entry.all_chunks_done.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        if *cancel_rx.borrow() {
                            if let Some(reason) = tr.take_failed_reason() {
                                let _ = write_control_msg(
                                    &mut tls,
                                    &ControlMsg::TransferFailed {
                                        transfer_id,
                                        reason: reason.clone(),
                                    },
                                )
                                .await;
                                tr.cleanup_uncommitted_staging();
                                tr.emit_error_once(&*callbacks, reason);
                            } else {
                                let _ = write_control_msg(
                                    &mut tls,
                                    &ControlMsg::TransferCancelled { transfer_id },
                                )
                                .await;
                                tr.cleanup_uncommitted_staging();
                                tr.emit_cancelled_once(&*callbacks);
                            }
                            return Ok(());
                        }
                        if entry.completed_chunks.load(Ordering::Acquire) >= entry.meta.total_chunks as u64 {
                            break;
                        }
                        tokio::select! {
                            _ = cancel_rx.changed() => {
                                continue;
                            }
                            msg_res = tokio::time::timeout(Duration::from_secs(30), frame_reader.next_msg(&mut tls)) => {
                                match msg_res {
                                    Ok(Ok(ControlMsg::Ping(ts))) => {
                                        let _ = write_control_msg(&mut tls, &ControlMsg::Pong(ts)).await;
                                    }
                                    Ok(Ok(ControlMsg::FileTrailer { transfer_id: tid, file_id: fid, full_blake3: fb })) if tid == transfer_id => {
                                        queued_trailers.push_back((fid, fb));
                                    }
                                    Ok(Ok(ControlMsg::TransferCancelled { transfer_id: cid })) if cid == transfer_id => {
                                        let _ = tr.cancel_tx.send(true);
                                        tr.cleanup_uncommitted_staging();
                                        tr.emit_cancelled_once(&*callbacks);
                                        return Ok(());
                                    }
                                    Ok(Ok(_)) => {}
                                    Ok(Err(_)) => {
                                        tr.cleanup_uncommitted_staging();
                                        tr.emit_error_once(&*callbacks, "Sender disconnected mid-transfer".to_string());
                                        return Ok(());
                                    }
                                    Err(_) => {
                                        tr.set_failed("Timed out waiting for chunks or heartbeat from sender".to_string());
                                    }
                                }
                            }
                            _ = notified => {}
                        }
                    }
                    tracing::info!("receiver: all chunks present for file_id={cur_fid}");

                    let part_path = entry.part_path.clone();
                    let hash_ok = tokio::task::spawn_blocking(move || -> Result<bool> {
                        let mut f = File::open(&part_path)?;
                        let mut hasher = blake3::Hasher::new();
                        let mut buf = vec![0u8; IO_SLICE_SIZE];
                        loop {
                            let n = f.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            hasher.update(&buf[..n]);
                        }
                        Ok(*hasher.finalize().as_bytes() == cur_hash)
                    })
                    .await??;

                    if !hash_ok {
                        let reason = format!("BLAKE3 verification failed on {}", entry.meta.rel_path);
                        let _ = tr.cancel_tx.send(true);
                        tr.cleanup_uncommitted_staging();
                        let _ = write_control_msg(
                            &mut tls,
                            &ControlMsg::TransferFailed {
                                transfer_id,
                                reason: reason.clone(),
                            },
                        )
                        .await;
                        tr.emit_error_once(&*callbacks, reason);
                        return Ok(());
                    }

                    *entry.part_file.lock().unwrap_or_else(|e| e.into_inner()) = None;

                    let use_subfolder = app_cfg
                        .lock()
                        .map(|c| c.use_linkjet_subfolder)
                        .unwrap_or(false);
                    let mut final_path = None;
                    let mut last_err = None;
                    for _ in 0..25 {
                        let committer_cl = committer.clone();
                        let part_p = entry.part_path.clone();
                        let rel_p = entry.sanitized_rel.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            committer_cl.commit_file(&part_p, &rel_p, use_subfolder)
                        })
                        .await?;
                        match res {
                            Ok(p) => {
                                final_path = Some(p);
                                break;
                            }
                            Err(e) => {
                                last_err = Some(e);
                                tokio::time::sleep(Duration::from_millis(40)).await;
                            }
                        }
                    }
                    let final_path = match final_path {
                        Some(p) => p,
                        None => {
                            let err_msg = last_err
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "commit failed".to_string());
                            let _ = tr.cancel_tx.send(true);
                            tr.cleanup_uncommitted_staging();
                            let _ = write_control_msg(
                                &mut tls,
                                &ControlMsg::TransferFailed {
                                    transfer_id,
                                    reason: err_msg.clone(),
                                },
                            )
                            .await;
                            tr.emit_error_once(&*callbacks, err_msg.clone());
                            return Err(anyhow!(err_msg));
                        }
                    };
                    entry.committed.store(true, Ordering::Release);

                    let state_file = entry.part_path.with_extension("linkjet-state");
                    let _ = std::fs::remove_file(state_file);

                    let file_name = entry
                        .sanitized_rel
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&entry.meta.rel_path)
                        .to_string();

                    let now_unix = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    if let Ok(mut cfg) = app_cfg.lock() {
                        let peer_name = cfg
                            .trusted_peer
                            .as_ref()
                            .map(|p| p.device_name.clone())
                            .unwrap_or_else(|| "Peer".to_string());
                        cfg.recent_transfers.insert(
                            0,
                            TransferRecord {
                                id: hex::encode(transfer_id),
                                file_name: file_name.clone(),
                                total_bytes: entry.meta.size,
                                outgoing: false,
                                peer_name,
                                timestamp_unix: now_unix,
                                success: true,
                                destination_path: Some(final_path.clone()),
                            },
                        );
                        cfg.recent_transfers.truncate(30);
                        let _ = cfg_store.save(&cfg);
                    }

                    callbacks.on_file_committed(file_name, final_path);
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::FileCommitted {
                            transfer_id,
                            file_id: cur_fid,
                        },
                    )
                    .await?;

                    let committed = tr.committed_count.fetch_add(1, Ordering::AcqRel) + 1;
                    tracing::info!("receiver: committed file_id={cur_fid} ({committed}/{})", tr.files.len());
                    if committed as usize == tr.files.len() {
                        tr.emit_complete_once(&*callbacks);
                        write_control_msg(&mut tls, &ControlMsg::TransferComplete { transfer_id }).await?;
                        tracing::info!("receiver: TransferComplete sent");
                        transfer_guard.tr = None;
                        if let Ok(mut map) = active_transfers.lock() {
                            map.remove(&transfer_id);
                        }
                        break;
                    }
                }
                if transfer_guard.tr.is_none() {
                    break;
                }
            }
            _ => {}
        }
    }

    drop(transfer_guard);
    if pending_peer_meta.is_some() {
        pairing_gate.clear_active_session();
        callbacks.on_pairing_failed("Peer disconnected before completing pairing".to_string());
    }
    let _ = tls.shutdown().await;
    Ok(())
}

async fn handle_data_stream(
    mut tls: ServerTlsStream<TcpStream>,
    active_transfers: Arc<Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
    callbacks: Arc<dyn ReceiverCallbacks>,
) -> Result<()> {
    let mut header_init = [0u8; 17];
    tokio::time::timeout(Duration::from_secs(30), tls.read_exact(&mut header_init))
        .await
        .map_err(|_| anyhow!("data stream init timeout"))??;
    let mut transfer_id = [0u8; 16];
    transfer_id.copy_from_slice(&header_init[..16]);
    let _stream_idx = header_init[16];

    let mut transfer = None;
    for _ in 0..40 {
        if let Some(t) = active_transfers.lock().unwrap_or_else(|e| e.into_inner()).get(&transfer_id).cloned() {
            transfer = Some(t);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let transfer = transfer.ok_or_else(|| anyhow!("unknown transfer_id on data stream"))?;

    let inner_res = run_data_stream_loop(&mut tls, _stream_idx, &transfer, &*callbacks).await;
    if let Err(ref e) = inner_res {
        if !*transfer.cancel_rx.borrow() {
            transfer.set_failed(format!("Data stream failed: {e}"));
        }
    }
    inner_res
}

async fn run_data_stream_loop(
    tls: &mut ServerTlsStream<TcpStream>,
    _stream_idx: u8,
    transfer: &Arc<ActiveIncomingTransfer>,
    callbacks: &dyn ReceiverCallbacks,
) -> Result<()> {
    let transfer_id = transfer.transfer_id;
    let mut cancel_rx = transfer.cancel_rx.clone();

    let mut hdr_buf = [0u8; ChunkHeader::WIRE_SIZE];
    let mut chunk_buf = vec![0u8; CHUNK_SIZE];
    tracing::info!("receiver: data stream loop started stream={_stream_idx}");

    loop {
        if *cancel_rx.borrow() {
            return Ok(());
        }
        tokio::select! {
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Ok(());
                }
            }
            read_res = tokio::time::timeout(Duration::from_secs(60), tls.read_exact(&mut hdr_buf)) => {
                read_res.map_err(|_| anyhow!("data stream idle timeout waiting for chunk header"))??;
            }
        }
        let hdr = decode_chunk_header(&hdr_buf)?;
        if hdr.is_eof() {
            tracing::info!("receiver: data stream EOF stream={_stream_idx}");
            break;
        }

        let entry = transfer
            .files
            .get(&hdr.file_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown file_id {}", hdr.file_id))?;

        if hdr.chunk_index >= entry.meta.total_chunks {
            return Err(anyhow!(
                "out-of-bounds chunk_index {} >= {}",
                hdr.chunk_index,
                entry.meta.total_chunks
            ));
        }

        let expected_len = if hdr.chunk_index + 1 == entry.meta.total_chunks {
            entry.meta.size - (hdr.chunk_index as u64 * entry.meta.chunk_size as u64)
        } else {
            entry.meta.chunk_size as u64
        };
        if hdr.payload_len as u64 != expected_len {
            return Err(anyhow!(
                "unexpected chunk len {} != expected {}",
                hdr.payload_len,
                expected_len
            ));
        }

        let len = hdr.payload_len as usize;
        tokio::time::timeout(Duration::from_secs(60), tls.read_exact(&mut chunk_buf[..len]))
            .await
            .map_err(|_| anyhow!("data stream timeout reading payload"))??;

        let data = chunk_buf[..len].to_vec();
        let expected_hash = hdr.chunk_blake3;
        let offset = hdr.chunk_index as u64 * entry.meta.chunk_size as u64;
        let file = entry
            .part_file
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow!("part file already closed"))?;
        let chunk_idx = hdr.chunk_index;
        let file_id = hdr.file_id;
        let entry_cl = entry.clone();
        let cancel_rx_cl = cancel_rx.clone();

        let was_newly_completed = tokio::task::spawn_blocking(move || -> Result<bool> {
            let actual_hash = *blake3::hash(&data).as_bytes();
            if actual_hash != expected_hash {
                return Err(anyhow!(
                    "chunk integrity failure: file={file_id} chunk={chunk_idx}"
                ));
            }
            pwrite_all(&file, offset, &data)?;
            if *cancel_rx_cl.borrow() {
                return Ok(false);
            }
            let mut dirty = entry_cl.dirty_chunks.lock().unwrap_or_else(|e| e.into_inner());
            let mut state = entry_cl.state.lock().unwrap_or_else(|e| e.into_inner());
            let already = state.resume_state().is_completed(chunk_idx);
            if !already && !*cancel_rx_cl.borrow() {
                *dirty += 1;
                let next_done = entry_cl.completed_chunks.load(Ordering::Acquire) + 1;
                if *dirty >= 16 || next_done >= entry_cl.meta.total_chunks as u64 {
                    *dirty = 0;
                    let _ = state.mark_chunk_completed(chunk_idx);
                } else {
                    state.mark_chunk_in_memory(chunk_idx);
                }
            }
            Ok(!already)
        })
        .await??;

        if was_newly_completed {
            let done_chunks = entry.completed_chunks.fetch_add(1, Ordering::AcqRel) + 1;
            if done_chunks >= entry.meta.total_chunks as u64 {
                entry.all_chunks_done.notify_waiters();
            }
            let done_bytes = transfer
                .bytes_received
                .fetch_add(len as u64, Ordering::AcqRel)
                + len as u64;
            let prev_high = transfer
                .highest_bytes_received
                .fetch_max(done_bytes, Ordering::AcqRel);
            let monotonic_done = prev_high.max(done_bytes);
            let session_bytes = transfer
                .session_bytes_received
                .fetch_add(len as u64, Ordering::AcqRel)
                + len as u64;
            let elapsed = transfer.started_at.elapsed().as_secs_f64().max(0.01);
            let bps = session_bytes as f64 / elapsed;
            callbacks.on_transfer_progress(transfer_id, monotonic_done, transfer.total_bytes, bps);
        }
    }

    let _ = tls.write_all(&[0xAC]).await;
    let _ = tls.flush().await;
    let _ = tls.shutdown().await;
    Ok(())
}
