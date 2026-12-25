use crate::net_utils::NetworkHooks;
use crate::storage::StorageCommitter;
#[cfg(unix)]
use crate::storage::sanitize_rel_path;
#[cfg(unix)]
use crate::transfer::sender::SendSource;
use crate::transfer::{CoreEvent, CoreEventSink, LinkJetEngine};
use anyhow::{anyhow, Result};
use linkjet_protocol::discovery::Platform;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum EngineFfiError {
    #[error("{msg}")]
    Message { msg: String },
}

impl From<anyhow::Error> for EngineFfiError {
    fn from(value: anyhow::Error) -> Self {
        Self::Message {
            msg: value.to_string(),
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPeerInfo {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub ip: String,
    pub online: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSettings {
    pub device_id: String,
    pub device_name: String,
    pub save_dir: Option<String>,
    pub use_linkjet_subfolder: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTransferRecord {
    pub id: String,
    pub file_name: String,
    pub total_bytes: u64,
    pub outgoing: bool,
    pub peer_name: String,
    pub timestamp_unix: u64,
    pub success: bool,
    pub destination_path: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSendFdItem {
    pub raw_fd: i32,
    pub rel_path: String,
    pub size: u64,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum FfiEngineEvent {
    PeerDiscovered { peer: FfiPeerInfo },
    PeerLost { device_id: String },
    PairingPinDisplay { session_id: String, peer_name: String, pin: String },
    PairingPinInputRequired { session_id: String, peer_name: String, error_hint: Option<String> },
    PairingCompleted { peer_name: String },
    PairingFailed { reason: String },
    Unpaired,
    DestinationNotConfigured,
    TransferStarted { transfer_id: String, total_bytes: u64, outgoing: bool },
    TransferProgress { transfer_id: String, bytes_done: u64, total_bytes: u64, speed_bps: f64, outgoing: bool },
    FileCommitted { file_name: String, final_path: String, outgoing: bool },
    TransferCompleted { transfer_id: String, outgoing: bool },
    TransferCancelled { transfer_id: String, outgoing: bool },
    TransferError { message: String },
}

#[uniffi::export(callback_interface)]
pub trait EngineEventListener: Send + Sync {
    fn on_event(&self, event: FfiEngineEvent);
}

#[uniffi::export(callback_interface)]
pub trait AndroidBridge: Send + Sync {
    fn bind_socket_fd(&self, fd: i32) -> bool;
    fn get_lan_probe_ips(&self) -> Vec<String>;
    fn is_destination_configured(&self) -> bool;
    fn commit_staged_file(&self, staged_path: String, rel_path: String, use_subfolder: bool) -> Option<String>;
}

struct BridgeNetworkHooks {
    bridge: Option<Arc<dyn AndroidBridge>>,
}

impl NetworkHooks for BridgeNetworkHooks {
    fn bind_socket_fd(&self, fd: i32) -> Result<()> {
        if let Some(ref b) = self.bridge {
            let _ = b.bind_socket_fd(fd);
        }
        Ok(())
    }

    fn extra_probe_ips(&self) -> Vec<Ipv4Addr> {
        self.bridge
            .as_ref()
            .map(|b| {
                b.get_lan_probe_ips()
                    .into_iter()
                    .filter_map(|s| s.parse::<Ipv4Addr>().ok())
                    .collect()
            })
            .unwrap_or_default()
    }
}

struct AndroidStorageCommitter {
    staging_dir: PathBuf,
    bridge: Arc<dyn AndroidBridge>,
}

impl StorageCommitter for AndroidStorageCommitter {
    fn is_configured(&self) -> bool {
        self.bridge.is_destination_configured()
    }

    fn staging_dir(&self) -> PathBuf {
        self.staging_dir.clone()
    }

    fn commit_file(&self, staged_part: &Path, rel_path: &Path, use_subfolder: bool) -> Result<String> {
        let rel = rel_path.to_string_lossy().replace('\\', "/");
        let staged = staged_part.to_string_lossy().to_string();
        self.bridge
            .commit_staged_file(staged, rel, use_subfolder)
            .ok_or_else(|| anyhow!("Android SAF commit failed"))
    }
}

struct ListenerAdapter {
    inner: Arc<dyn EngineEventListener>,
}

impl CoreEventSink for ListenerAdapter {
    fn on_event(&self, event: CoreEvent) {
        let ffi_ev = match event {
            CoreEvent::PeerDiscovered(p) => FfiEngineEvent::PeerDiscovered {
                peer: FfiPeerInfo {
                    device_id: p.device_id.to_string(),
                    device_name: p.device_name,
                    platform: format!("{:?}", p.platform),
                    ip: p.ip.to_string(),
                    online: true,
                },
            },
            CoreEvent::PeerLost(id) => FfiEngineEvent::PeerLost {
                device_id: id.to_string(),
            },
            CoreEvent::PairingPinDisplay {
                session_id,
                peer_name,
                pin,
            } => FfiEngineEvent::PairingPinDisplay {
                session_id: session_id.to_string(),
                peer_name,
                pin,
            },
            CoreEvent::PairingPinInputRequired {
                session_id,
                peer_name,
                error_hint,
            } => FfiEngineEvent::PairingPinInputRequired {
                session_id: session_id.to_string(),
                peer_name,
                error_hint,
            },
            CoreEvent::PairingCompleted(p) => FfiEngineEvent::PairingCompleted {
                peer_name: p.device_name,
            },
            CoreEvent::PairingFailed(reason) => FfiEngineEvent::PairingFailed { reason },
            CoreEvent::Unpaired => FfiEngineEvent::Unpaired,
            CoreEvent::DestinationNotConfigured => FfiEngineEvent::DestinationNotConfigured,
            CoreEvent::TransferStarted {
                transfer_id,
                total_bytes,
                outgoing,
            } => FfiEngineEvent::TransferStarted {
                transfer_id,
                total_bytes,
                outgoing,
            },
            CoreEvent::TransferProgress {
                transfer_id,
                bytes_done,
                total_bytes,
                speed_bps,
                outgoing,
            } => FfiEngineEvent::TransferProgress {
                transfer_id,
                bytes_done,
                total_bytes,
                speed_bps,
                outgoing,
            },
            CoreEvent::FileCommitted {
                file_name,
                final_path,
                outgoing,
            } => FfiEngineEvent::FileCommitted {
                file_name,
                final_path,
                outgoing,
            },
            CoreEvent::TransferCompleted {
                transfer_id,
                outgoing,
            } => FfiEngineEvent::TransferCompleted {
                transfer_id,
                outgoing,
            },
            CoreEvent::TransferCancelled {
                transfer_id,
                outgoing,
            } => FfiEngineEvent::TransferCancelled {
                transfer_id,
                outgoing,
            },
            CoreEvent::TransferError(message) => FfiEngineEvent::TransferError { message },
        };
        self.inner.on_event(ffi_ev);
    }
}

#[derive(uniffi::Object)]
pub struct LinkJetEngineHandle {
    engine: Arc<LinkJetEngine>,
}

#[uniffi::export]
impl LinkJetEngineHandle {
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        device_name: String,
        listener: Box<dyn EngineEventListener>,
        android_bridge: Option<Box<dyn AndroidBridge>>,
    ) -> std::result::Result<Arc<Self>, EngineFfiError> {
        let bridge_arc: Option<Arc<dyn AndroidBridge>> = android_bridge.map(Arc::from);
        let hooks = Arc::new(BridgeNetworkHooks {
            bridge: bridge_arc.clone(),
        });
        let data_path = PathBuf::from(&data_dir);
        let custom_committer = bridge_arc.map(|b| {
            Arc::new(AndroidStorageCommitter {
                staging_dir: data_path.join("staging"),
                bridge: b,
            }) as Arc<dyn StorageCommitter>
        });
        let sink = Arc::new(ListenerAdapter {
            inner: Arc::from(listener),
        });
        let platform = if cfg!(target_os = "android") {
            Platform::Android
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        };

        let engine = LinkJetEngine::new(
            data_path,
            device_name,
            platform,
            hooks,
            custom_committer,
            sink,
        )?;
        Ok(Arc::new(Self { engine }))
    }

    pub fn start_listening(&self) -> std::result::Result<(), EngineFfiError> {
        self.engine.start()?;
        Ok(())
    }

    pub fn stop_listening(&self) {
        self.engine.stop();
    }

    pub fn trigger_discovery(&self) {
        self.engine.trigger_discovery();
    }

    pub fn on_network_changed(&self) {
        self.engine.on_network_changed();
    }

    pub fn set_save_dir(&self, path: Option<String>) -> std::result::Result<(), EngineFfiError> {
        self.engine.set_save_dir(path.map(PathBuf::from))?;
        Ok(())
    }

    pub fn set_use_subfolder(&self, enabled: bool) -> std::result::Result<(), EngineFfiError> {
        self.engine.set_use_subfolder(enabled)?;
        Ok(())
    }

    pub fn get_settings(&self) -> FfiSettings {
        let cfg = self.engine.get_config();
        FfiSettings {
            device_id: cfg.device_id.to_string(),
            device_name: cfg.device_name,
            save_dir: cfg.save_dir.map(|p| p.to_string_lossy().to_string()),
            use_linkjet_subfolder: cfg.use_linkjet_subfolder,
        }
    }

    pub fn get_paired_peer(&self) -> Option<FfiPeerInfo> {
        let cfg = self.engine.get_config();
        let disc = self.engine.get_discovered_peers();
        cfg.trusted_peer.map(|tp| {
            let live = disc.into_iter().find(|d| d.cert_fingerprint == tp.cert_fingerprint);
            FfiPeerInfo {
                device_id: tp.device_id.to_string(),
                device_name: tp.device_name,
                platform: format!("{:?}", tp.platform),
                ip: live.as_ref().map(|d| d.ip.to_string()).unwrap_or_default(),
                online: live.is_some(),
            }
        })
    }

    pub fn get_discovered_peers(&self) -> Vec<FfiPeerInfo> {
        self.engine
            .get_discovered_peers()
            .into_iter()
            .map(|p| FfiPeerInfo {
                device_id: p.device_id.to_string(),
                device_name: p.device_name,
                platform: format!("{:?}", p.platform),
                ip: p.ip.to_string(),
                online: true,
            })
            .collect()
    }

    pub fn get_recent_transfers(&self) -> Vec<FfiTransferRecord> {
        self.engine
            .get_config()
            .recent_transfers
            .into_iter()
            .map(|r| FfiTransferRecord {
                id: r.id,
                file_name: r.file_name,
                total_bytes: r.total_bytes,
                outgoing: r.outgoing,
                peer_name: r.peer_name,
                timestamp_unix: r.timestamp_unix,
                success: r.success,
                destination_path: r.destination_path,
            })
            .collect()
    }

    pub fn start_pairing(&self, peer_id: String) -> std::result::Result<(), EngineFfiError> {
        let uuid = Uuid::parse_str(&peer_id).map_err(|e| EngineFfiError::Message {
            msg: e.to_string(),
        })?;
        self.engine.start_pairing(uuid)?;
        Ok(())
    }

    pub fn submit_pair_pin(&self, session_id: String, pin: String) -> std::result::Result<(), EngineFfiError> {
        let uuid = Uuid::parse_str(&session_id).map_err(|e| EngineFfiError::Message {
            msg: e.to_string(),
        })?;
        self.engine.submit_pair_pin(uuid, pin)?;
        Ok(())
    }

    pub fn unpair(&self) -> std::result::Result<(), EngineFfiError> {
        self.engine.unpair()?;
        Ok(())
    }

    pub fn cancel_pairing(&self, session_id: String) -> std::result::Result<(), EngineFfiError> {
        let uuid = Uuid::parse_str(&session_id).map_err(|e| EngineFfiError::Message {
            msg: e.to_string(),
        })?;
        self.engine.cancel_pairing(uuid);
        Ok(())
    }

    pub fn clear_transfer_history(&self) -> std::result::Result<(), EngineFfiError> {
        self.engine.clear_transfer_history()?;
        Ok(())
    }

    pub fn set_device_name(&self, name: String) -> std::result::Result<(), EngineFfiError> {
        self.engine.set_device_name(name)?;
        Ok(())
    }

    pub fn send_paths(&self, paths: Vec<String>) -> std::result::Result<(), EngineFfiError> {
        let bufs = paths.into_iter().map(PathBuf::from).collect();
        self.engine.send_paths(bufs)?;
        Ok(())
    }

    pub fn cancel_transfer(&self) -> bool {
        self.engine.cancel_active_transfer()
    }

    pub fn send_fd_items(&self, items: Vec<FfiSendFdItem>) -> std::result::Result<(), EngineFfiError> {
        #[cfg(unix)]
        {
            use std::os::unix::io::FromRawFd;
            // Wrap every raw_fd in RAII File immediately so any subsequent error closes all FDs.
            let opened: Vec<(Arc<std::fs::File>, String, u64)> = items
                .into_iter()
                .map(|item| {
                    // SAFETY: Kotlin detached ParcelFileDescriptor ownership directly to Rust core.
                    let file = unsafe { std::fs::File::from_raw_fd(item.raw_fd) };
                    (Arc::new(file), item.rel_path, item.size)
                })
                .collect();

            let mut sources = Vec::with_capacity(opened.len());
            for (file, raw_rel, size) in opened {
                let rel = sanitize_rel_path(&raw_rel)?;
                sources.push(SendSource::RawFd {
                    file,
                    rel_path: rel,
                    size,
                });
            }
            self.engine.send_sources(sources)?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = items;
            Err(EngineFfiError::Message {
                msg: "send_fd_items is only supported on Unix/Android".to_string(),
            })
        }
    }
}
