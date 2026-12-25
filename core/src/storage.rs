use anyhow::{anyhow, Context, Result};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_windows_reserved(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or("");
    let trimmed = base.trim_end_matches(['.', ' ']);
    let upper = trimmed.to_ascii_uppercase();
    WINDOWS_RESERVED.contains(&upper.as_str())
}

pub fn sanitize_rel_path(rel: &str) -> Result<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return Err(anyhow!("empty or invalid relative path"));
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(anyhow!("absolute paths are forbidden"));
    }
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return Err(anyhow!("drive-prefixed paths are forbidden"));
    }

    let normalized = rel.replace('\\', "/");
    let mut clean = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(anyhow!("unsafe path segment in '{rel}'"));
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Err(anyhow!("trailing dot or space in filename '{part}'"));
        }
        if part.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) {
            return Err(anyhow!("illegal filename character in '{part}'"));
        }
        if is_windows_reserved(part) {
            return Err(anyhow!("reserved filename '{part}' is forbidden"));
        }
        clean.push(part);
    }

    if clean.components().all(|c| !matches!(c, Component::Normal(_))) {
        return Err(anyhow!("no normal path components in '{rel}'"));
    }
    Ok(clean)
}

pub fn resolve_destination_base(save_dir: &Path, use_subfolder: bool) -> PathBuf {
    if use_subfolder {
        save_dir.join("LinkJet")
    } else {
        save_dir.to_path_buf()
    }
}

pub fn resolve_unique_path(dest: &Path) -> PathBuf {
    if !dest.exists() {
        return dest.to_path_buf();
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new(""));
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = dest.extension().and_then(|e| e.to_str());

    for idx in 1..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({idx}).{e}"),
            _ => format!("{stem} ({idx})"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let fallback_name = match ext {
        Some(e) if !e.is_empty() => format!("{stem}_{}.{e}", &suffix[..8]),
        _ => format!("{stem}_{}", &suffix[..8]),
    };
    parent.join(fallback_name)
}

/// Normalizes a path segment for cross-platform safety without aborting transfers
/// when source OS allows characters forbidden on Windows (e.g. `:`, `?`, trailing `.`).
pub fn normalize_transfer_segment(raw: &str) -> String {
    let mut cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return "file.bin".to_string();
    }
    if is_windows_reserved(&cleaned) {
        return format!("_{cleaned}");
    }
    cleaned
}

pub fn compute_quick_hash(path: &Path, size: u64) -> Result<[u8; 32]> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut buf = vec![0u8; 64 * 1024];
    let n = file.read(&mut buf)?;
    hasher.update(&buf[..n]);
    Ok(*hasher.finalize().as_bytes())
}

pub trait StorageCommitter: Send + Sync {
    fn is_configured(&self) -> bool;
    fn staging_dir(&self) -> PathBuf;
    fn update_save_dir(&self, _save_dir: Option<PathBuf>) {}
    fn commit_file(&self, staged_part: &Path, rel_path: &Path, use_subfolder: bool) -> Result<String>;
}

#[derive(Debug)]
pub struct NativeStorageCommitter {
    save_dir: Mutex<Option<PathBuf>>,
    staging_dir: PathBuf,
}

impl NativeStorageCommitter {
    pub fn new(save_dir: PathBuf, staging_dir: PathBuf) -> Self {
        Self {
            save_dir: Mutex::new(Some(save_dir)),
            staging_dir,
        }
    }

    pub fn with_optional(save_dir: Option<PathBuf>, staging_dir: PathBuf) -> Self {
        Self {
            save_dir: Mutex::new(save_dir),
            staging_dir,
        }
    }
}

impl StorageCommitter for NativeStorageCommitter {
    fn is_configured(&self) -> bool {
        self.save_dir.lock().unwrap().is_some()
    }

    fn staging_dir(&self) -> PathBuf {
        self.staging_dir.clone()
    }

    fn update_save_dir(&self, save_dir: Option<PathBuf>) {
        *self.save_dir.lock().unwrap() = save_dir;
    }

    fn commit_file(&self, staged_part: &Path, rel_path: &Path, use_subfolder: bool) -> Result<String> {
        let root = self
            .save_dir
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("destination folder not configured"))?;
        let base = resolve_destination_base(&root, use_subfolder);
        let raw_target = base.join(rel_path);
        if let Some(parent) = raw_target.parent() {
            fs::create_dir_all(parent)?;
        }
        let final_target = resolve_unique_path(&raw_target);
        if fs::rename(staged_part, &final_target).is_err() {
            if let Err(e) = fs::copy(staged_part, &final_target) {
                let _ = fs::remove_file(&final_target);
                return Err(e.into());
            }
            fs::remove_file(staged_part)?;
        }
        Ok(final_target.to_string_lossy().to_string())
    }
}
