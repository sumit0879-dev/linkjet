use anyhow::{Context, Result};
use linkjet_protocol::discovery::Platform;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub device_id: Uuid,
    pub device_name: String,
    pub platform: Platform,
    pub cert_fingerprint: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRecord {
    pub id: String,
    pub file_name: String,
    pub total_bytes: u64,
    pub outgoing: bool,
    pub peer_name: String,
    pub timestamp_unix: u64,
    pub success: bool,
    pub destination_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub device_id: Uuid,
    pub device_name: String,
    pub platform: Platform,
    /// User-selected destination folder; None until explicitly picked.
    pub save_dir: Option<PathBuf>,
    /// When true, received files go into `<save_dir>/LinkJet/...`.
    pub use_linkjet_subfolder: bool,
    /// Strictly 1-to-1 paired peer.
    pub trusted_peer: Option<TrustedPeer>,
    pub recent_transfers: Vec<TransferRecord>,
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    base_dir: PathBuf,
}

impl ConfigStore {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    fn config_path(&self) -> PathBuf {
        self.base_dir.join("config.json")
    }

    pub fn load_or_init(&self, default_name: &str, platform: Platform) -> Result<AppConfig> {
        fs::create_dir_all(&self.base_dir)?;
        let path = self.config_path();
        if path.exists() {
            let raw = fs::read_to_string(&path).context("read config.json")?;
            let cfg: AppConfig = serde_json::from_str(&raw).context("parse config.json")?;
            return Ok(cfg);
        }
        let cfg = AppConfig {
            device_id: Uuid::new_v4(),
            device_name: default_name.to_string(),
            platform,
            save_dir: None,
            use_linkjet_subfolder: false,
            trusted_peer: None,
            recent_transfers: Vec::new(),
        };
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn save(&self, cfg: &AppConfig) -> Result<()> {
        fs::create_dir_all(&self.base_dir)?;
        let tmp = self.base_dir.join("config.json.tmp");
        let json = serde_json::to_string_pretty(cfg)?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, self.config_path())?;
        Ok(())
    }

    pub fn unpair(&self) -> Result<AppConfig> {
        let path = self.config_path();
        let raw = fs::read_to_string(&path).context("config missing for unpair")?;
        let mut cfg: AppConfig = serde_json::from_str(&raw)?;
        cfg.trusted_peer = None;
        self.save(&cfg)?;
        Ok(cfg)
    }
}
