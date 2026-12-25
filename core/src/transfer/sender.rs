use crate::pacing::BandwidthPacer;
use crate::storage::{compute_quick_hash, normalize_transfer_segment};
use crate::transfer::stream_io::{
    connect_tls, pread_exact, read_control_msg, write_control_msg, ControlFrameReader,
};
use anyhow::{anyhow, Result};
use linkjet_protocol::constants::{
    CHUNK_SIZE, DEFAULT_STREAMS, IO_SLICE_SIZE, RTT_PING_INTERVAL_MS, STREAM_ROLE_CONTROL,
    STREAM_ROLE_DATA,
};
use linkjet_protocol::transfer::{
    encode_chunk_header, ChunkHeader, ControlMsg, FileMeta, TransferOffer,
};
use rand::RngCore;
use rustls::ClientConfig;
use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::JoinSet;

#[derive(Debug)]
pub enum SendSource {
    FilePath {
        abs_path: PathBuf,
        rel_path: PathBuf,
    },
    #[cfg(unix)]
    RawFd {
        file: Arc<File>,
        rel_path: PathBuf,
        size: u64,
    },
}

enum SourceBacking {
    FilePath(PathBuf),
    #[cfg(unix)]
    RawFd(Arc<File>),
}

struct PreparedSource {
    meta: FileMeta,
    backing: SourceBacking,
    cached_file: StdMutex<Option<Arc<File>>>,
    remaining_chunks: AtomicU64,
}

impl PreparedSource {
    fn open_or_get_file(&self) -> Result<Arc<File>> {
        match &self.backing {
            SourceBacking::FilePath(p) => {
                let mut g = self.cached_file.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref f) = *g {
                    return Ok(f.clone());
                }
                let opened = Arc::new(File::open(p)?);
                *g = Some(opened.clone());
                Ok(opened)
            }
            #[cfg(unix)]
            SourceBacking::RawFd(f) => Ok(f.clone()),
        }
    }

    fn release_if_chunks_done(&self) {
        if self.remaining_chunks.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let SourceBacking::FilePath(_) = self.backing {
                *self.cached_file.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ChunkJob {
    file_idx: usize,
    chunk_index: u32,
    payload_len: u32,
}

pub trait ProgressReporter: Send + Sync {
    fn on_progress(&self, transfer_id: [u8; 16], bytes_sent: u64, total_bytes: u64, bps: f64);
}

fn make_unique_rel(raw_rel: &Path, seen: &mut HashSet<String>) -> PathBuf {
    let mut parts: Vec<String> = raw_rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(normalize_transfer_segment(&s.to_string_lossy())),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        parts.push("file.bin".to_string());
    }
    let last_orig = parts.pop().unwrap();
    let parent = parts.iter().collect::<PathBuf>();
    let candidate = parent.join(&last_orig);
    if seen.insert(candidate.to_string_lossy().to_ascii_lowercase()) {
        return candidate;
    }
    let p_last = Path::new(&last_orig);
    let stem = p_last.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p_last.extension().and_then(|s| s.to_str());
    for idx in 1..10_000 {
        let renamed = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({idx}).{e}"),
            _ => format!("{stem} ({idx})"),
        };
        let next = parent.join(&renamed);
        if seen.insert(next.to_string_lossy().to_ascii_lowercase()) {
            return next;
        }
    }
    parent.join(format!(
        "{stem}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ))
}

pub fn deduplicate_send_sources(sources: Vec<SendSource>) -> Vec<SendSource> {
    let mut seen = HashSet::with_capacity(sources.len());
    sources
        .into_iter()
        .map(|src| match src {
            SendSource::FilePath { abs_path, rel_path } => SendSource::FilePath {
                abs_path,
                rel_path: make_unique_rel(&rel_path, &mut seen),
            },
            #[cfg(unix)]
            SendSource::RawFd {
                file,
                rel_path,
                size,
            } => SendSource::RawFd {
                file,
                rel_path: make_unique_rel(&rel_path, &mut seen),
                size,
            },
        })
        .collect()
}

pub fn collect_send_sources(paths: &[PathBuf]) -> Result<Vec<SendSource>> {
    let mut raw_sources = Vec::new();
    for p in paths {
        if !p.exists() {
            return Err(anyhow!("path does not exist: {}", p.display()));
        }
        if p.is_file() {
            let name = p
                .file_name()
                .ok_or_else(|| anyhow!("missing filename"))?;
            raw_sources.push(SendSource::FilePath {
                abs_path: p.clone(),
                rel_path: PathBuf::from(name),
            });
        } else if p.is_dir() {
            let root_name = p
                .file_name()
                .ok_or_else(|| anyhow!("missing folder name"))?;
            walk_dir(p, Path::new(root_name), &mut raw_sources)?;
        }
    }
    Ok(deduplicate_send_sources(raw_sources))
}

fn walk_dir(dir: &Path, rel_prefix: &Path, out: &mut Vec<SendSource>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = rel_prefix.join(entry.file_name());
        if meta.is_dir() {
            walk_dir(&path, &rel, out)?;
        } else if meta.is_file() {
            out.push(SendSource::FilePath {
                abs_path: path,
                rel_path: rel,
            });
        }
    }
    Ok(())
}

pub async fn send_transfer(
    peer_addr: SocketAddr,
    peer_fp: [u8; 32],
    client_cfg: Arc<ClientConfig>,
    hooks: Arc<dyn crate::net_utils::NetworkHooks>,
    sources: Vec<SendSource>,
    reporter: Option<Arc<dyn ProgressReporter>>,
) -> Result<[u8; 16]> {
    send_transfer_with_cancel(peer_addr, peer_fp, client_cfg, hooks, sources, reporter, None).await
}

pub async fn send_transfer_with_cancel(
    peer_addr: SocketAddr,
    peer_fp: [u8; 32],
    client_cfg: Arc<ClientConfig>,
    hooks: Arc<dyn crate::net_utils::NetworkHooks>,
    sources: Vec<SendSource>,
    reporter: Option<Arc<dyn ProgressReporter>>,
    external_cancel: Option<watch::Receiver<bool>>,
) -> Result<[u8; 16]> {
    let mut transfer_id = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut transfer_id);
    send_transfer_with_id_and_cancel(
        transfer_id,
        peer_addr,
        peer_fp,
        client_cfg,
        hooks,
        sources,
        reporter,
        external_cancel,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn send_transfer_with_id_and_cancel(
    transfer_id: [u8; 16],
    peer_addr: SocketAddr,
    peer_fp: [u8; 32],
    client_cfg: Arc<ClientConfig>,
    hooks: Arc<dyn crate::net_utils::NetworkHooks>,
    sources: Vec<SendSource>,
    reporter: Option<Arc<dyn ProgressReporter>>,
    external_cancel: Option<watch::Receiver<bool>>,
) -> Result<[u8; 16]> {
    if sources.is_empty() {
        return Err(anyhow!("no files to send"));
    }

    let (local_cancel_tx, mut local_cancel_rx) = watch::channel(false);
    if let Some(mut ext) = external_cancel {
        if *ext.borrow() {
            return Err(anyhow!("Transfer cancelled by user"));
        }
        let tx = local_cancel_tx.clone();
        tokio::spawn(async move {
            while ext.changed().await.is_ok() {
                if *ext.borrow() {
                    let _ = tx.send(true);
                    break;
                }
            }
        });
    }

    let mut prepared = Vec::with_capacity(sources.len());
    let mut total_bytes = 0u64;

    let prep_cancel = local_cancel_rx.clone();
    let prep_res = tokio::task::spawn_blocking(move || -> Result<(Vec<PreparedSource>, u64)> {
        let mut out = Vec::with_capacity(sources.len());
        let mut bytes_acc = 0u64;
        for (idx, src) in sources.into_iter().enumerate() {
            if *prep_cancel.borrow() {
                return Err(anyhow!("Transfer cancelled by user"));
            }
            match src {
                SendSource::FilePath { abs_path, rel_path } => {
                    let meta_fs = std::fs::metadata(&abs_path)?;
                    let size = meta_fs.len();
                    let quick_hash = compute_quick_hash(&abs_path, size)?;
                    let total_chunks = size.div_ceil(CHUNK_SIZE as u64) as u32;
                    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
                    bytes_acc += size;
                    out.push(PreparedSource {
                        meta: FileMeta {
                            file_id: idx as u32,
                            rel_path: rel_str,
                            size,
                            chunk_size: CHUNK_SIZE as u32,
                            total_chunks,
                            quick_hash,
                        },
                        backing: SourceBacking::FilePath(abs_path),
                        cached_file: StdMutex::new(None),
                        remaining_chunks: AtomicU64::new(0),
                    });
                }
                #[cfg(unix)]
                SendSource::RawFd {
                    file,
                    rel_path,
                    size,
                } => {
                    let mut buf = vec![0u8; 64 * 1024];
                    let to_read = (size as usize).min(buf.len());
                    if to_read > 0 {
                        pread_exact(&file, 0, &mut buf[..to_read])?;
                    }
                    let mut h = blake3::Hasher::new();
                    h.update(&size.to_le_bytes());
                    h.update(&buf[..to_read]);
                    let quick_hash = *h.finalize().as_bytes();
                    let total_chunks = size.div_ceil(CHUNK_SIZE as u64) as u32;
                    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
                    bytes_acc += size;
                    out.push(PreparedSource {
                        meta: FileMeta {
                            file_id: idx as u32,
                            rel_path: rel_str,
                            size,
                            chunk_size: CHUNK_SIZE as u32,
                            total_chunks,
                            quick_hash,
                        },
                        backing: SourceBacking::RawFd(file),
                        cached_file: StdMutex::new(None),
                        remaining_chunks: AtomicU64::new(0),
                    });
                }
            }
        }
        Ok((out, bytes_acc))
    })
    .await??;
    prepared = prep_res.0;
    total_bytes = prep_res.1;

    let (mut ctrl_tls, _) = tokio::select! {
        _ = local_cancel_rx.changed() => return Err(anyhow!("Transfer cancelled by user")),
        res = connect_tls(
            peer_addr,
            client_cfg.clone(),
            Some(peer_fp),
            false,
            hooks.as_ref(),
        ) => res?,
    };
    tokio::time::timeout(Duration::from_secs(10), ctrl_tls.write_all(&[STREAM_ROLE_CONTROL]))
        .await
        .map_err(|_| anyhow!("control role write timed out"))??;
    tokio::time::timeout(Duration::from_secs(10), ctrl_tls.flush())
        .await
        .map_err(|_| anyhow!("control role flush timed out"))??;

    let offer = TransferOffer {
        transfer_id,
        total_bytes,
        files: prepared.iter().map(|p| p.meta.clone()).collect(),
    };
    tokio::time::timeout(
        Duration::from_secs(15),
        write_control_msg(&mut ctrl_tls, &ControlMsg::TransferOffer(offer)),
    )
    .await
    .map_err(|_| anyhow!("TransferOffer send timed out"))??;
    tracing::info!("sender: TransferOffer sent");

    let accept = tokio::select! {
        _ = local_cancel_rx.changed() => {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                write_control_msg(&mut ctrl_tls, &ControlMsg::TransferCancelled { transfer_id }),
            ).await;
            return Err(anyhow!("Transfer cancelled by user"));
        }
        msg = tokio::time::timeout(Duration::from_secs(30), read_control_msg(&mut ctrl_tls)) => match msg {
            Ok(Ok(ControlMsg::TransferAccept(a))) => {
                tracing::info!("sender: TransferAccept received");
                a
            }
            Ok(Ok(ControlMsg::TransferRejected { reason, .. })) => {
                return Err(anyhow!("transfer rejected: {reason:?}"));
            }
            Ok(Ok(other)) => return Err(anyhow!("unexpected reply to TransferOffer: {other:?}")),
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(anyhow!("Timed out waiting for receiver acceptance")),
        }
    };

    let mut queue = VecDeque::new();
    let mut pre_done_bytes = 0u64;
    for (file_idx, p) in prepared.iter().enumerate() {
        let resume = accept
            .resume_states
            .iter()
            .find(|r| r.file_id == p.meta.file_id);
        let mut scheduled_for_file = 0u64;
        for c in 0..p.meta.total_chunks {
            let chunk_len = if c + 1 == p.meta.total_chunks {
                (p.meta.size - c as u64 * p.meta.chunk_size as u64) as u32
            } else {
                p.meta.chunk_size
            };
            if resume.map(|r| r.is_completed(c)).unwrap_or(false) {
                pre_done_bytes += chunk_len as u64;
            } else {
                scheduled_for_file += 1;
                queue.push_back(ChunkJob {
                    file_idx,
                    chunk_index: c,
                    payload_len: chunk_len,
                });
            }
        }
        p.remaining_chunks.store(scheduled_for_file, Ordering::Release);
    }

    let pacer = Arc::new(BandwidthPacer::new(125_000_000.0));
    let (ctrl_out_tx, mut ctrl_out_rx) = mpsc::unbounded_channel::<ControlMsg>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Result<()>>();
    let peer_failure = Arc::new(StdMutex::new(None::<String>));
    let hash_cancel = Arc::new(AtomicBool::new(false));

    // Single-owner cancel-safe control stream task
    let pacer_for_pong = pacer.clone();
    let cancel_tx_for_ctrl = local_cancel_tx.clone();
    let mut cancel_rx_for_ctrl = local_cancel_rx.clone();
    let peer_failure_for_ctrl = peer_failure.clone();
    let mut ctrl_task = tokio::spawn(async move {
        let mut reader = ControlFrameReader::new();
        let mut ping_iv = tokio::time::interval(Duration::from_millis(RTT_PING_INTERVAL_MS));
        ping_iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let ping_epoch = Instant::now();
        let result: Result<()> = loop {
            if *cancel_rx_for_ctrl.borrow() {
                if let Some(reason) = peer_failure_for_ctrl
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                {
                    break Err(anyhow!("receiver failed: {reason}"));
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(3),
                    write_control_msg(&mut ctrl_tls, &ControlMsg::TransferCancelled { transfer_id }),
                )
                .await;
                break Err(anyhow!("Transfer cancelled by user"));
            }
            tokio::select! {
                _ = cancel_rx_for_ctrl.changed() => {
                    continue;
                }
                _ = ping_iv.tick() => {
                    let ts = ping_epoch.elapsed().as_micros() as u64;
                    match tokio::time::timeout(
                        Duration::from_secs(12),
                        write_control_msg(&mut ctrl_tls, &ControlMsg::Ping(ts)),
                    ).await {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => break Err(e),
                        Err(_) => break Err(anyhow!("Control connection ping write timed out")),
                    }
                }
                Some(out_msg) = ctrl_out_rx.recv() => {
                    match tokio::time::timeout(
                        Duration::from_secs(15),
                        write_control_msg(&mut ctrl_tls, &out_msg),
                    ).await {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => break Err(e),
                        Err(_) => break Err(anyhow!("Control message write timed out")),
                    }
                }
                msg_res = reader.next_msg(&mut ctrl_tls) => {
                    match msg_res {
                        Ok(ControlMsg::Pong(sent_us)) => {
                            let now_us = ping_epoch.elapsed().as_micros() as u64;
                            pacer_for_pong.record_rtt(Duration::from_micros(now_us.saturating_sub(sent_us)));
                        }
                        Ok(ControlMsg::TransferComplete { .. }) => break Ok(()),
                        Ok(ControlMsg::TransferCancelled { .. }) => {
                            if let Ok(mut g) = peer_failure_for_ctrl.lock() {
                                if g.is_none() {
                                    *g = Some("__PEER_CANCELLED__".to_string());
                                }
                            }
                            let _ = cancel_tx_for_ctrl.send(true);
                            break Err(anyhow!("Transfer cancelled by peer"));
                        }
                        Ok(ControlMsg::TransferFailed { reason, .. }) => {
                            if let Ok(mut g) = peer_failure_for_ctrl.lock() {
                                *g = Some(reason.clone());
                            }
                            let _ = cancel_tx_for_ctrl.send(true);
                            break Err(anyhow!("receiver failed: {reason}"));
                        }
                        Ok(_) => {}
                        Err(e) => break Err(e),
                    }
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), ctrl_tls.shutdown()).await;
        let _ = done_tx.send(result);
    });

    let prepared_arc = Arc::new(prepared);

    // Compute full-file BLAKE3 hashes in parallel while checking cancel flag per slice
    let mut full_hashes_fut = {
        let prep_for_hash = prepared_arc.clone();
        let hash_cancel_cl = hash_cancel.clone();
        tokio::task::spawn_blocking(move || -> Result<Vec<(u32, [u8; 32])>> {
            let mut hashes = Vec::with_capacity(prep_for_hash.len());
            let mut buf = vec![0u8; IO_SLICE_SIZE];
            for src in prep_for_hash.iter() {
                if hash_cancel_cl.load(Ordering::Acquire) {
                    return Err(anyhow!("Transfer cancelled"));
                }
                let f = src.open_or_get_file()?;
                let size = src.meta.size;
                let mut hasher = blake3::Hasher::new();
                let mut offset = 0u64;
                while offset < size {
                    if hash_cancel_cl.load(Ordering::Acquire) {
                        return Err(anyhow!("Transfer cancelled"));
                    }
                    let want = ((size - offset) as usize).min(buf.len());
                    pread_exact(&f, offset, &mut buf[..want])?;
                    hasher.update(&buf[..want]);
                    offset += want as u64;
                }
                hashes.push((src.meta.file_id, *hasher.finalize().as_bytes()));
            }
            Ok(hashes)
        })
    };

    let shared_queue = Arc::new(Mutex::new(queue));
    let bytes_sent = Arc::new(AtomicU64::new(pre_done_bytes));
    let session_bytes_sent = Arc::new(AtomicU64::new(0));
    let started_at = Instant::now();

    let num_streams = DEFAULT_STREAMS.min(total_bytes.div_ceil(CHUNK_SIZE as u64).max(1) as usize);
    let mut workers = JoinSet::new();

    for stream_idx in 0..num_streams {
        let client_cfg = client_cfg.clone();
        let hooks = hooks.clone();
        let queue = shared_queue.clone();
        let prepared = prepared_arc.clone();
        let pacer = pacer.clone();
        let bytes_sent = bytes_sent.clone();
        let session_bytes_sent = session_bytes_sent.clone();
        let reporter = reporter.clone();
        let mut cancel_rx = local_cancel_rx.clone();

        workers.spawn(async move {
            let (mut tls, _) = tokio::select! {
                _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                res = connect_tls(
                    peer_addr,
                    client_cfg,
                    Some(peer_fp),
                    true,
                    hooks.as_ref(),
                ) => res?,
            };

            let mut init = [0u8; 18];
            init[0] = STREAM_ROLE_DATA;
            init[1..17].copy_from_slice(&transfer_id);
            init[17] = stream_idx as u8;
            tokio::select! {
                _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                res = tokio::time::timeout(Duration::from_secs(15), tls.write_all(&init)) => {
                    res.map_err(|_| anyhow!("data stream header write timed out"))??;
                }
            }

            loop {
                if *cancel_rx.borrow() {
                    return Err(anyhow!("Transfer cancelled"));
                }
                let job = {
                    let mut q = queue.lock().await;
                    q.pop_front()
                };
                let Some(job) = job else { break; };

                let src = &prepared[job.file_idx];
                let offset = job.chunk_index as u64 * src.meta.chunk_size as u64;
                let len = job.payload_len as usize;
                let prep_cl = prepared.clone();
                let file_idx = job.file_idx;

                let (chunk_buf, chunk_hash) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, [u8; 32])> {
                    let item = &prep_cl[file_idx];
                    let file = item.open_or_get_file()?;
                    let mut b = vec![0u8; len];
                    pread_exact(&file, offset, &mut b)?;
                    item.release_if_chunks_done();
                    let h = *blake3::hash(&b).as_bytes();
                    Ok((b, h))
                })
                .await??;

                let hdr = ChunkHeader {
                    file_id: src.meta.file_id,
                    chunk_index: job.chunk_index,
                    payload_len: job.payload_len,
                    chunk_blake3: chunk_hash,
                };
                tokio::select! {
                    _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                    res = tokio::time::timeout(Duration::from_secs(30), tls.write_all(&encode_chunk_header(&hdr))) => {
                        res.map_err(|_| anyhow!("chunk header write timed out"))??;
                    }
                }

                let mut sent_slice = 0usize;
                while sent_slice < len {
                    if *cancel_rx.borrow() {
                        return Err(anyhow!("Transfer cancelled"));
                    }
                    let slice_end = (sent_slice + IO_SLICE_SIZE).min(len);
                    let slice_len = slice_end - sent_slice;
                    tokio::select! {
                        _ = cancel_rx.changed() => {
                            if *cancel_rx.borrow() {
                                return Err(anyhow!("Transfer cancelled"));
                            }
                        }
                        _ = pacer.acquire(slice_len) => {}
                    }
                    tokio::select! {
                        _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                        res = tokio::time::timeout(
                            Duration::from_secs(45),
                            tls.write_all(&chunk_buf[sent_slice..slice_end]),
                        ) => {
                            res.map_err(|_| anyhow!("chunk payload write timed out"))??;
                        }
                    }
                    pacer.record_observed_bytes(slice_len as u64);
                    sent_slice = slice_end;
                }

                let total_done = bytes_sent.fetch_add(len as u64, Ordering::AcqRel) + len as u64;
                let session_done =
                    session_bytes_sent.fetch_add(len as u64, Ordering::AcqRel) + len as u64;
                if let Some(ref rep) = reporter {
                    let bps = session_done as f64 / started_at.elapsed().as_secs_f64().max(0.01);
                    rep.on_progress(transfer_id, total_done, total_bytes, bps);
                }
            }

            tokio::select! {
                _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                res = tokio::time::timeout(Duration::from_secs(15), tls.write_all(&encode_chunk_header(&ChunkHeader::eof()))) => {
                    res.map_err(|_| anyhow!("EOF marker write timed out"))??;
                }
            }
            tokio::select! {
                _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                res = tokio::time::timeout(Duration::from_secs(15), tls.flush()) => {
                    res.map_err(|_| anyhow!("data stream flush timed out"))??;
                }
            }
            let mut ack = [0u8; 1];
            tokio::select! {
                _ = cancel_rx.changed() => return Err(anyhow!("Transfer cancelled")),
                res = tokio::time::timeout(Duration::from_secs(20), tls.read_exact(&mut ack)) => {
                    match res {
                        Ok(Ok(_)) if ack[0] == 0xAC => {}
                        Ok(Ok(other)) => return Err(anyhow!("unexpected data stream ack 0x{other:02x}")),
                        Ok(Err(e)) => return Err(anyhow!("receiver closed data stream without ack: {e}")),
                        Err(_) => return Err(anyhow!("timed out waiting for data stream ack")),
                    }
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), tls.shutdown()).await;
            Ok::<(), anyhow::Error>(())
        });
    }

    struct CleanupGuard {
        cancel_tx: watch::Sender<bool>,
        hash_cancel: Arc<AtomicBool>,
        hash_abort: tokio::task::AbortHandle,
        ctrl_abort: tokio::task::AbortHandle,
    }
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            self.hash_cancel.store(true, Ordering::Release);
            let _ = self.cancel_tx.send(true);
            self.hash_abort.abort();
            self.ctrl_abort.abort();
        }
    }
    let _cleanup = CleanupGuard {
        cancel_tx: local_cancel_tx.clone(),
        hash_cancel: hash_cancel.clone(),
        hash_abort: full_hashes_fut.abort_handle(),
        ctrl_abort: ctrl_task.abort_handle(),
    };

    let map_failure = |fallback: anyhow::Error| -> anyhow::Error {
        if let Ok(g) = peer_failure.lock() {
            if let Some(ref reason) = *g {
                if reason == "__PEER_CANCELLED__" {
                    return anyhow!("Transfer cancelled by peer");
                }
                return anyhow!("receiver failed: {reason}");
            }
        }
        fallback
    };

    loop {
        tokio::select! {
            _ = local_cancel_rx.changed() => {
                if *local_cancel_rx.borrow() {
                    workers.abort_all();
                    let _ = tokio::time::timeout(Duration::from_secs(4), &mut ctrl_task).await;
                    return Err(map_failure(anyhow!("Transfer cancelled")));
                }
            }
            next = workers.join_next() => {
                match next {
                    Some(Ok(Ok(()))) => {}
                    Some(Ok(Err(e))) => {
                        workers.abort_all();
                        let _ = local_cancel_tx.send(true);
                        let _ = tokio::time::timeout(Duration::from_secs(4), &mut ctrl_task).await;
                        return Err(map_failure(e));
                    }
                    Some(Err(join_err)) => {
                        workers.abort_all();
                        let _ = local_cancel_tx.send(true);
                        let _ = tokio::time::timeout(Duration::from_secs(4), &mut ctrl_task).await;
                        return Err(map_failure(anyhow!("worker task failed: {join_err}")));
                    }
                    None => break,
                }
            }
        }
    }
    tracing::info!("sender: all data workers joined");

    let full_hashes = tokio::select! {
        _ = local_cancel_rx.changed() => {
            if *local_cancel_rx.borrow() {
                let _ = tokio::time::timeout(Duration::from_secs(4), &mut ctrl_task).await;
                return Err(map_failure(anyhow!("Transfer cancelled")));
            }
            unreachable!()
        }
        res = &mut full_hashes_fut => match res {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => return Err(map_failure(e)),
            Err(e) => return Err(map_failure(anyhow!("hash task failed: {e}"))),
        }
    };
    tracing::info!("sender: full hashes computed, sending FileTrailer(s)");
    for (file_id, full_blake3) in full_hashes {
        ctrl_out_tx
            .send(ControlMsg::FileTrailer {
                transfer_id,
                file_id,
                full_blake3,
            })
            .map_err(|_| map_failure(anyhow!("control channel closed")))?;
    }
    tracing::info!("sender: waiting for TransferComplete");

    let final_res = tokio::time::timeout(Duration::from_secs(120), done_rx)
        .await
        .map_err(|_| map_failure(anyhow!("Timed out waiting for receiver to commit files")))?
        .map_err(|_| map_failure(anyhow!("control channel dropped before TransferComplete")))?;
    let _ = tokio::time::timeout(Duration::from_secs(4), &mut ctrl_task).await;
    final_res.map_err(&map_failure)?;
    tracing::info!("sender: TransferComplete received");

    Ok(transfer_id)
}
