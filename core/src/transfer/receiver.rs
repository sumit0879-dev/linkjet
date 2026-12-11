use crate::config::{AppConfig, ConfigStore, TransferRecord, TrustedPeer};
use crate::crypto::{generate_pin, sha256_fingerprint, DeviceIdentity, PairingResponder};
use crate::net_utils::{configure_socket, NetworkHooks};
use crate::storage::{sanitize_rel_path, StorageCommitter};
use crate::transfer::state::{StagedFileHandle, TransferStateStore};
use crate::transfer::stream_io::{pwrite_all, read_control_msg, write_control_msg};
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
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Notify;
use tokio_rustls::server::TlsStream as ServerTlsStream;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

pub trait ReceiverCallbacks: Send + Sync + 'static {
    fn on_pairing_pin(&self, session_id: Uuid, peer_name: String, pin: String);
    fn on_peer_paired(&self, peer: TrustedPeer);
    fn on_destination_missing(&self);
    fn on_transfer_progress(&self, transfer_id: [u8; 16], done: u64, total: u64, bps: f64);
    fn on_file_committed(&self, file_name: String, final_path: String);
    fn on_transfer_complete(&self, transfer_id: [u8; 16]);
}

struct ActiveFileEntry {
    meta: FileMeta,
    sanitized_rel: PathBuf,
    part_file: Mutex<Option<Arc<File>>>,
    part_path: PathBuf,
    state: Mutex<StagedFileHandle>,
    dirty_chunks: Mutex<u32>,
    completed_chunks: AtomicU64,
    all_chunks_done: Notify,
}

struct ActiveIncomingTransfer {
    transfer_id: [u8; 16],
    total_bytes: u64,
    bytes_received: AtomicU64,
    started_at: Instant,
    files: HashMap<u32, Arc<ActiveFileEntry>>,
    committed_count: AtomicU64,
}

pub struct TransferServer {
    local_addr: SocketAddr,
    shutdown: Arc<Notify>,
}

impl TransferServer {
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        bind_addr: SocketAddr,
        identity: DeviceIdentity,
        server_cfg: Arc<ServerConfig>,
        app_cfg: Arc<Mutex<AppConfig>>,
        cfg_store: ConfigStore,
        committer: Arc<Mutex<Box<dyn StorageCommitter>>>,
        hooks: Arc<dyn NetworkHooks>,
        callbacks: Arc<dyn ReceiverCallbacks>,
    ) -> Result<Self> {
        let socket = if bind_addr.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        socket.set_reuseaddr(true)?;
        {
            let sock_ref = SockRef::from(&socket);
            configure_socket(&sock_ref, false, hooks.as_ref())?;
        }
        socket.bind(bind_addr)?;
        let listener = socket.listen(64)?;
        let local_addr = listener.local_addr()?;

        let acceptor = TlsAcceptor::from(server_cfg);
        let active_transfers: Arc<tokio::sync::Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>> =
            Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let shutdown = Arc::new(Notify::new());

        let shutdown_loop = shutdown.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_loop.notified() => break,
                    res = listener.accept() => {
                        let Ok((tcp, _peer_addr)) = res else { continue; };
                        let acceptor = acceptor.clone();
                        let identity = identity.clone();
                        let app_cfg = app_cfg.clone();
                        let cfg_store = cfg_store.clone();
                        let committer = committer.clone();
                        let hooks = hooks.clone();
                        let callbacks = callbacks.clone();
                        let active_transfers = active_transfers.clone();

                        tokio::spawn(async move {
                            if let Err(e) = handle_connection(
                                tcp,
                                acceptor,
                                identity,
                                app_cfg,
                                cfg_store,
                                committer,
                                hooks,
                                callbacks,
                                active_transfers,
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
            shutdown,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_waiters();
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    identity: DeviceIdentity,
    app_cfg: Arc<Mutex<AppConfig>>,
    cfg_store: ConfigStore,
    committer: Arc<Mutex<Box<dyn StorageCommitter>>>,
    hooks: Arc<dyn NetworkHooks>,
    callbacks: Arc<dyn ReceiverCallbacks>,
    active_transfers: Arc<tokio::sync::Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
) -> Result<()> {
    let mut tls = acceptor.accept(tcp).await?;
    let peer_fp = {
        let certs = tls
            .get_ref()
            .1
            .peer_certificates()
            .ok_or_else(|| anyhow!("peer certificate missing"))?;
        sha256_fingerprint(certs[0].as_ref())
    };

    let mut role = [0u8; 1];
    tls.read_exact(&mut role).await?;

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
            )
            .await
        }
        STREAM_ROLE_DATA => {
            // Re-configure socket for DSCP CS1 data priority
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
    committer: Arc<Mutex<Box<dyn StorageCommitter>>>,
    callbacks: Arc<dyn ReceiverCallbacks>,
    active_transfers: Arc<tokio::sync::Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
) -> Result<()> {
    let mut pairing_responder: Option<(Uuid, String, linkjet_protocol::discovery::Platform, PairingResponder)> = None;
    let mut current_transfer: Option<Arc<ActiveIncomingTransfer>> = None;

    while let Ok(msg) = read_control_msg(&mut tls).await {
        match msg {
            ControlMsg::Ping(ts) => {
                write_control_msg(&mut tls, &ControlMsg::Pong(ts)).await?;
            }
            ControlMsg::PairRequest(req) => {
                let pin = generate_pin();
                let session_id = Uuid::new_v4();
                let mut nonce_b = [0u8; 16];
                rand::thread_rng().fill_bytes(&mut nonce_b);

                callbacks.on_pairing_pin(session_id, req.device_name.clone(), pin.clone());
                let responder = PairingResponder::new(
                    pin,
                    req.nonce_a,
                    nonce_b,
                    peer_fp,
                    identity.fingerprint,
                );
                pairing_responder = Some((req.device_id, req.device_name, req.platform, responder));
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
                if let Some((dev_id, ref dev_name, platform, ref mut resp)) = pairing_responder {
                    match resp.verify(&verify.hmac_proof) {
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
                            callbacks.on_peer_paired(trusted);
                            write_control_msg(
                                &mut tls,
                                &ControlMsg::PairResult(PairResult {
                                    accepted: true,
                                    reason: None,
                                }),
                            )
                            .await?;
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

                let (is_configured, staging_dir) = {
                    let guard = committer.lock().unwrap();
                    (guard.is_configured(), guard.staging_dir())
                };
                if !is_configured {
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

                let state_store = TransferStateStore::new(staging_dir);
                let mut files_map = HashMap::new();
                let mut resume_states: Vec<FileResumeState> = Vec::with_capacity(offer.files.len());
                let mut pre_done_bytes = 0u64;

                for fmeta in &offer.files {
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
                            meta: fmeta.clone(),
                            sanitized_rel: sanitized,
                            part_file: Mutex::new(Some(part_file)),
                            part_path,
                            state: Mutex::new(handle),
                            dirty_chunks: Mutex::new(0),
                            completed_chunks: AtomicU64::new(done_chunks),
                            all_chunks_done: Notify::new(),
                        }),
                    );
                    resume_states.push(rs);
                }

                let transfer = Arc::new(ActiveIncomingTransfer {
                    transfer_id: offer.transfer_id,
                    total_bytes: offer.total_bytes,
                    bytes_received: AtomicU64::new(pre_done_bytes),
                    started_at: Instant::now(),
                    files: files_map,
                    committed_count: AtomicU64::new(0),
                });
                active_transfers
                    .lock()
                    .await
                    .insert(offer.transfer_id, transfer.clone());
                current_transfer = Some(transfer);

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
                let Some(ref tr) = current_transfer else {
                    continue;
                };
                if tr.transfer_id != transfer_id {
                    continue;
                }
                let Some(entry) = tr.files.get(&file_id).cloned() else {
                    continue;
                };

                tracing::info!("receiver: FileTrailer received for file_id={file_id}");
                loop {
                    let notified = entry.all_chunks_done.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if entry.completed_chunks.load(Ordering::Acquire) >= entry.meta.total_chunks as u64 {
                        break;
                    }
                    notified.await;
                }
                tracing::info!("receiver: all chunks present for file_id={file_id}");

                // Verify full-file BLAKE3 in blocking pool (bounded 256 KB buffer)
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
                    Ok(*hasher.finalize().as_bytes() == full_blake3)
                })
                .await??;

                if !hash_ok {
                    write_control_msg(
                        &mut tls,
                        &ControlMsg::TransferFailed {
                            transfer_id,
                            reason: format!("BLAKE3 mismatch on {}", entry.meta.rel_path),
                        },
                    )
                    .await?;
                    break;
                }

                // Release open part_file handle before renaming/moving on Windows
                *entry.part_file.lock().unwrap() = None;

                let use_subfolder = app_cfg
                    .lock()
                    .map(|c| c.use_linkjet_subfolder)
                    .unwrap_or(false);
                let mut final_path = None;
                let mut last_err = None;
                for _ in 0..10 {
                    let res = {
                        let guard = committer.lock().unwrap();
                        guard.commit_file(&entry.part_path, &entry.sanitized_rel, use_subfolder)
                    };
                    match res {
                        Ok(p) => {
                            final_path = Some(p);
                            break;
                        }
                        Err(e) => {
                            last_err = Some(e);
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                    }
                }
                let final_path = match final_path {
                    Some(p) => p,
                    None => return Err(last_err.unwrap()),
                };
                if let Ok(s) = entry.state.lock() {
                    let _ = s.persist();
                }
                // Remove .linkjet-state file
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
                        file_id,
                    },
                )
                .await?;

                let committed = tr.committed_count.fetch_add(1, Ordering::AcqRel) + 1;
                tracing::info!("receiver: committed file_id={file_id} ({committed}/{})", tr.files.len());
                if committed as usize == tr.files.len() {
                    active_transfers.lock().await.remove(&transfer_id);
                    callbacks.on_transfer_complete(transfer_id);
                    write_control_msg(&mut tls, &ControlMsg::TransferComplete { transfer_id }).await?;
                    tracing::info!("receiver: TransferComplete sent");
                    break;
                }
            }
            _ => {}
        }
    }

    if let Some(tr) = current_transfer {
        active_transfers.lock().await.remove(&tr.transfer_id);
    }
    let _ = tls.shutdown().await;
    Ok(())
}

async fn handle_data_stream(
    mut tls: ServerTlsStream<TcpStream>,
    active_transfers: Arc<tokio::sync::Mutex<HashMap<[u8; 16], Arc<ActiveIncomingTransfer>>>>,
    callbacks: Arc<dyn ReceiverCallbacks>,
) -> Result<()> {
    let mut header_init = [0u8; 17];
    tls.read_exact(&mut header_init).await?;
    let mut transfer_id = [0u8; 16];
    transfer_id.copy_from_slice(&header_init[..16]);
    let _stream_idx = header_init[16];

    let mut transfer = None;
    for _ in 0..40 {
        if let Some(t) = active_transfers.lock().await.get(&transfer_id).cloned() {
            transfer = Some(t);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let transfer = transfer.ok_or_else(|| anyhow!("unknown transfer_id on data stream"))?;

    let mut hdr_buf = [0u8; ChunkHeader::WIRE_SIZE];
    let mut chunk_buf = vec![0u8; CHUNK_SIZE];
    tracing::info!("receiver: data stream loop started stream={_stream_idx}");

    loop {
        tls.read_exact(&mut hdr_buf).await?;
        let hdr = decode_chunk_header(&hdr_buf)?;
        if hdr.is_eof() {
            tracing::info!("receiver: data stream EOF stream={_stream_idx}");
            break;
        }
        let len = hdr.payload_len as usize;
        tls.read_exact(&mut chunk_buf[..len]).await?;
        tracing::info!("receiver: got chunk file={} idx={} len={}", hdr.file_id, hdr.chunk_index, len);

        let actual_hash = *blake3::hash(&chunk_buf[..len]).as_bytes();
        if actual_hash != hdr.chunk_blake3 {
            return Err(anyhow!(
                "chunk integrity failure: file={} chunk={}",
                hdr.file_id,
                hdr.chunk_index
            ));
        }

        let entry = transfer
            .files
            .get(&hdr.file_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown file_id {}", hdr.file_id))?;

        let offset = hdr.chunk_index as u64 * entry.meta.chunk_size as u64;
        let data = chunk_buf[..len].to_vec();
        let file = entry
            .part_file
            .lock()
            .unwrap()
            .as_ref()
            .cloned()
            .ok_or_else(|| anyhow!("part file already closed"))?;
        tokio::task::spawn_blocking(move || pwrite_all(&file, offset, &data)).await??;

        let done_chunks = entry.completed_chunks.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut dirty = entry.dirty_chunks.lock().unwrap();
            *dirty += 1;
            let mut state = entry.state.lock().unwrap();
            if *dirty >= 16 || done_chunks >= entry.meta.total_chunks as u64 {
                *dirty = 0;
                let _ = state.mark_chunk_completed(hdr.chunk_index);
            } else {
                state.mark_chunk_in_memory(hdr.chunk_index);
            }
        }
        if done_chunks >= entry.meta.total_chunks as u64 {
            entry.all_chunks_done.notify_waiters();
        }

        let done_bytes = transfer
            .bytes_received
            .fetch_add(len as u64, Ordering::AcqRel)
            + len as u64;
        let elapsed = transfer.started_at.elapsed().as_secs_f64().max(0.001);
        let bps = done_bytes as f64 / elapsed;
        callbacks.on_transfer_progress(transfer_id, done_bytes, transfer.total_bytes, bps);
    }

    let _ = tls.write_all(&[0xAC]).await;
    let _ = tls.flush().await;
    let _ = tls.shutdown().await;
    Ok(())
}
