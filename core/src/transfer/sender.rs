use crate::pacing::BandwidthPacer;
use crate::storage::compute_quick_hash;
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
use std::collections::VecDeque;
use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch, Mutex};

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

struct PreparedSource {
    meta: FileMeta,
    file: Arc<File>,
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

pub fn collect_send_sources(paths: &[PathBuf]) -> Result<Vec<SendSource>> {
    let mut out = Vec::new();
    for p in paths {
        if !p.exists() {
            return Err(anyhow!("path does not exist: {}", p.display()));
        }
        if p.is_file() {
            let name = p
                .file_name()
                .ok_or_else(|| anyhow!("missing filename"))?;
            out.push(SendSource::FilePath {
                abs_path: p.clone(),
                rel_path: PathBuf::from(name),
            });
        } else if p.is_dir() {
            let root_name = p
                .file_name()
                .ok_or_else(|| anyhow!("missing folder name"))?;
            walk_dir(p, Path::new(root_name), &mut out)?;
        }
    }
    Ok(out)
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

    for (idx, src) in sources.into_iter().enumerate() {
        if *local_cancel_rx.borrow() {
            return Err(anyhow!("Transfer cancelled by user"));
        }
        match src {
            SendSource::FilePath { abs_path, rel_path } => {
                let meta_fs = std::fs::metadata(&abs_path)?;
                let size = meta_fs.len();
                let quick_hash = compute_quick_hash(&abs_path, size)?;
                let total_chunks = size.div_ceil(CHUNK_SIZE as u64) as u32;
                let rel_str = rel_path.to_string_lossy().replace('\\', "/");
                let file = Arc::new(File::open(&abs_path)?);
                total_bytes += size;
                prepared.push(PreparedSource {
                    meta: FileMeta {
                        file_id: idx as u32,
                        rel_path: rel_str,
                        size,
                        chunk_size: CHUNK_SIZE as u32,
                        total_chunks,
                        quick_hash,
                    },
                    file,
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
                total_bytes += size;
                prepared.push(PreparedSource {
                    meta: FileMeta {
                        file_id: idx as u32,
                        rel_path: rel_str,
                        size,
                        chunk_size: CHUNK_SIZE as u32,
                        total_chunks,
                        quick_hash,
                    },
                    file,
                });
            }
        }
    }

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
    ctrl_tls.write_all(&[STREAM_ROLE_CONTROL]).await?;
    ctrl_tls.flush().await?;

    let offer = TransferOffer {
        transfer_id,
        total_bytes,
        files: prepared.iter().map(|p| p.meta.clone()).collect(),
    };
    write_control_msg(&mut ctrl_tls, &ControlMsg::TransferOffer(offer)).await?;
    tracing::info!("sender: TransferOffer sent");

    let accept = tokio::select! {
        _ = local_cancel_rx.changed() => {
            let _ = write_control_msg(&mut ctrl_tls, &ControlMsg::TransferCancelled { transfer_id }).await;
            return Err(anyhow!("Transfer cancelled by user"));
        }
        msg = read_control_msg(&mut ctrl_tls) => match msg? {
            ControlMsg::TransferAccept(a) => {
                tracing::info!("sender: TransferAccept received");
                a
            }
            ControlMsg::TransferRejected { reason, .. } => {
                return Err(anyhow!("transfer rejected: {reason:?}"));
            }
            other => return Err(anyhow!("unexpected reply to TransferOffer: {other:?}")),
        }
    };

    let mut queue = VecDeque::new();
    let mut pre_done_bytes = 0u64;
    for (file_idx, p) in prepared.iter().enumerate() {
        let resume = accept
            .resume_states
            .iter()
            .find(|r| r.file_id == p.meta.file_id);
        for c in 0..p.meta.total_chunks {
            let chunk_len = if c + 1 == p.meta.total_chunks {
                (p.meta.size - c as u64 * p.meta.chunk_size as u64) as u32
            } else {
                p.meta.chunk_size
            };
            if resume.map(|r| r.is_completed(c)).unwrap_or(false) {
                pre_done_bytes += chunk_len as u64;
            } else {
                queue.push_back(ChunkJob {
                    file_idx,
                    chunk_index: c,
                    payload_len: chunk_len,
                });
            }
        }
    }

    let pacer = Arc::new(BandwidthPacer::new(125_000_000.0));
    let (ctrl_out_tx, mut ctrl_out_rx) = mpsc::unbounded_channel::<ControlMsg>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Result<()>>();

    // Single-owner cancel-safe control stream task (eliminates tokio::io::split BiLock contention)
    let pacer_for_pong = pacer.clone();
    let cancel_tx_for_ctrl = local_cancel_tx.clone();
    let mut cancel_rx_for_ctrl = local_cancel_rx.clone();
    let mut ctrl_task = tokio::spawn(async move {
        let mut reader = ControlFrameReader::new();
        let mut ping_iv = tokio::time::interval(Duration::from_millis(RTT_PING_INTERVAL_MS));
        let ping_epoch = Instant::now();
        let result: Result<()> = loop {
            if *cancel_rx_for_ctrl.borrow() {
                let _ = write_control_msg(&mut ctrl_tls, &ControlMsg::TransferCancelled { transfer_id }).await;
                break Err(anyhow!("Transfer cancelled by user"));
            }
            tokio::select! {
                _ = cancel_rx_for_ctrl.changed() => {
                    if *cancel_rx_for_ctrl.borrow() {
                        let _ = write_control_msg(&mut ctrl_tls, &ControlMsg::TransferCancelled { transfer_id }).await;
                        break Err(anyhow!("Transfer cancelled by user"));
                    }
                }
                _ = ping_iv.tick() => {
                    let ts = ping_epoch.elapsed().as_micros() as u64;
                    if let Err(e) = write_control_msg(&mut ctrl_tls, &ControlMsg::Ping(ts)).await {
                        break Err(e);
                    }
                }
                Some(out_msg) = ctrl_out_rx.recv() => {
                    if let Err(e) = write_control_msg(&mut ctrl_tls, &out_msg).await {
                        break Err(e);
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
                            let _ = cancel_tx_for_ctrl.send(true);
                            break Err(anyhow!("Transfer cancelled by peer"));
                        }
                        Ok(ControlMsg::TransferFailed { reason, .. }) => {
                            let _ = cancel_tx_for_ctrl.send(true);
                            break Err(anyhow!("receiver failed: {reason}"));
                        }
                        Ok(_) => {}
                        Err(e) => break Err(e),
                    }
                }
            }
        };
        let _ = ctrl_tls.shutdown().await;
        let _ = done_tx.send(result);
    });

    // Compute full-file BLAKE3 hashes in parallel while data streams run
    let mut full_hashes_fut = {
        let files: Vec<(u32, Arc<File>, u64)> = prepared
            .iter()
            .map(|p| (p.meta.file_id, p.file.clone(), p.meta.size))
            .collect();
        tokio::task::spawn_blocking(move || -> Result<Vec<(u32, [u8; 32])>> {
            let mut hashes = Vec::with_capacity(files.len());
            let mut buf = vec![0u8; IO_SLICE_SIZE];
            for (fid, f, size) in files {
                let mut hasher = blake3::Hasher::new();
                let mut offset = 0u64;
                while offset < size {
                    let want = ((size - offset) as usize).min(buf.len());
                    pread_exact(&f, offset, &mut buf[..want])?;
                    hasher.update(&buf[..want]);
                    offset += want as u64;
                }
                hashes.push((fid, *hasher.finalize().as_bytes()));
            }
            Ok(hashes)
        })
    };

    struct CleanupGuard {
        cancel_tx: watch::Sender<bool>,
        hash_abort: tokio::task::AbortHandle,
        ctrl_abort: tokio::task::AbortHandle,
    }
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = self.cancel_tx.send(true);
            self.hash_abort.abort();
            self.ctrl_abort.abort();
        }
    }
    let _cleanup = CleanupGuard {
        cancel_tx: local_cancel_tx.clone(),
        hash_abort: full_hashes_fut.abort_handle(),
        ctrl_abort: ctrl_task.abort_handle(),
    };

    let shared_queue = Arc::new(Mutex::new(queue));
    let prepared_arc = Arc::new(prepared);
    let bytes_sent = Arc::new(AtomicU64::new(pre_done_bytes));
    let session_bytes_sent = Arc::new(AtomicU64::new(0));
    let started_at = Instant::now();

    let num_streams = DEFAULT_STREAMS.min(total_bytes.div_ceil(CHUNK_SIZE as u64).max(1) as usize);
    let mut workers = Vec::with_capacity(num_streams);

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

        workers.push(tokio::spawn(async move {
            if *cancel_rx.borrow() {
                return Err(anyhow!("Transfer cancelled"));
            }
            let (mut tls, _) = connect_tls(
                peer_addr,
                client_cfg,
                Some(peer_fp),
                true,
                hooks.as_ref(),
            )
            .await?;

            let mut init = [0u8; 18];
            init[0] = STREAM_ROLE_DATA;
            init[1..17].copy_from_slice(&transfer_id);
            init[17] = stream_idx as u8;
            tls.write_all(&init).await?;

            let mut chunk_buf = vec![0u8; CHUNK_SIZE];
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
                let file = src.file.clone();

                let data = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                    let mut b = vec![0u8; len];
                    pread_exact(&file, offset, &mut b)?;
                    Ok(b)
                })
                .await??;
                chunk_buf[..len].copy_from_slice(&data);

                let chunk_hash = *blake3::hash(&chunk_buf[..len]).as_bytes();
                let hdr = ChunkHeader {
                    file_id: src.meta.file_id,
                    chunk_index: job.chunk_index,
                    payload_len: job.payload_len,
                    chunk_blake3: chunk_hash,
                };
                tls.write_all(&encode_chunk_header(&hdr)).await?;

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
                    tls.write_all(&chunk_buf[sent_slice..slice_end]).await?;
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

            tls.write_all(&encode_chunk_header(&ChunkHeader::eof()))
                .await?;
            tls.flush().await?;
            let mut ack = [0u8; 1];
            let _ = tls.read_exact(&mut ack).await;
            let _ = tls.shutdown().await;
            Ok::<(), anyhow::Error>(())
        }));
    }

    for w in workers {
        tokio::select! {
            _ = local_cancel_rx.changed() => {
                if *local_cancel_rx.borrow() {
                    let _ = (&mut ctrl_task).await;
                    return Err(anyhow!("Transfer cancelled"));
                }
            }
            res = w => {
                res??;
            }
        }
    }
    tracing::info!("sender: all data workers joined");

    let full_hashes = (&mut full_hashes_fut).await??;
    tracing::info!("sender: full hashes computed, sending FileTrailer(s)");
    for (file_id, full_blake3) in full_hashes {
        ctrl_out_tx
            .send(ControlMsg::FileTrailer {
                transfer_id,
                file_id,
                full_blake3,
            })
            .map_err(|_| anyhow!("control channel closed"))?;
    }
    tracing::info!("sender: waiting for TransferComplete");

    let final_res = done_rx
        .await
        .map_err(|_| anyhow!("control channel dropped before TransferComplete"))?;
    let _ = (&mut ctrl_task).await;
    final_res?;
    tracing::info!("sender: TransferComplete received");

    Ok(transfer_id)
}
