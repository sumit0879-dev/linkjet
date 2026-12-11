use anyhow::Result;
use linkjet_protocol::transfer::FileResumeState;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedResumeMeta {
    rel_path: String,
    size: u64,
    total_chunks: u32,
    quick_hash: [u8; 32],
    completed_bitmap: Vec<u8>,
}

pub struct TransferStateStore {
    staging_dir: PathBuf,
}

pub struct StagedFileHandle {
    file_id: u32,
    part_path: PathBuf,
    state_path: PathBuf,
    meta: PersistedResumeMeta,
}

impl TransferStateStore {
    pub fn new(staging_dir: PathBuf) -> Self {
        Self { staging_dir }
    }

    fn key_hex(rel_path: &str, size: u64, quick_hash: &[u8; 32]) -> String {
        let mut h = blake3::Hasher::new();
        h.update(rel_path.as_bytes());
        h.update(&size.to_le_bytes());
        h.update(quick_hash);
        hex::encode(&h.finalize().as_bytes()[..16])
    }

    pub fn open_or_resume(
        &self,
        file_id: u32,
        rel_path: &str,
        size: u64,
        total_chunks: u32,
        quick_hash: [u8; 32],
    ) -> Result<StagedFileHandle> {
        fs::create_dir_all(&self.staging_dir)?;
        let key = Self::key_hex(rel_path, size, &quick_hash);
        let part_path = self.staging_dir.join(format!("{key}.linkjet-part"));
        let state_path = self.staging_dir.join(format!("{key}.linkjet-state"));

        let meta = if state_path.exists() && part_path.exists() {
            if let Ok(raw) = fs::read_to_string(&state_path) {
                if let Ok(existing) = serde_json::from_str::<PersistedResumeMeta>(&raw) {
                    if existing.size == size
                        && existing.quick_hash == quick_hash
                        && existing.total_chunks == total_chunks
                    {
                        existing
                    } else {
                        Self::init_fresh(&part_path, rel_path, size, total_chunks, quick_hash)?
                    }
                } else {
                    Self::init_fresh(&part_path, rel_path, size, total_chunks, quick_hash)?
                }
            } else {
                Self::init_fresh(&part_path, rel_path, size, total_chunks, quick_hash)?
            }
        } else {
            Self::init_fresh(&part_path, rel_path, size, total_chunks, quick_hash)?
        };

        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&part_path)?;
        f.set_len(size)?;

        let handle = StagedFileHandle {
            file_id,
            part_path,
            state_path,
            meta,
        };
        handle.persist()?;
        Ok(handle)
    }

    fn init_fresh(
        part_path: &Path,
        rel_path: &str,
        size: u64,
        total_chunks: u32,
        quick_hash: [u8; 32],
    ) -> Result<PersistedResumeMeta> {
        let f = File::create(part_path)?;
        f.set_len(size)?;
        let resume = FileResumeState::new_empty(0, total_chunks);
        Ok(PersistedResumeMeta {
            rel_path: rel_path.to_string(),
            size,
            total_chunks,
            quick_hash,
            completed_bitmap: resume.completed_bitmap,
        })
    }
}

impl StagedFileHandle {
    pub fn part_path(&self) -> &Path {
        &self.part_path
    }

    pub fn resume_state(&self) -> FileResumeState {
        FileResumeState {
            file_id: self.file_id,
            completed_bitmap: self.meta.completed_bitmap.clone(),
        }
    }

    pub fn mark_chunk_in_memory(&mut self, chunk_index: u32) {
        let mut state = FileResumeState {
            file_id: self.file_id,
            completed_bitmap: std::mem::take(&mut self.meta.completed_bitmap),
        };
        state.mark_completed(chunk_index);
        self.meta.completed_bitmap = state.completed_bitmap;
    }

    pub fn mark_chunk_completed(&mut self, chunk_index: u32) -> Result<()> {
        self.mark_chunk_in_memory(chunk_index);
        self.persist()
    }

    pub fn persist(&self) -> Result<()> {
        let tmp = self.state_path.with_extension("linkjet-state.tmp");
        let json = serde_json::to_string(&self.meta)?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &self.state_path)?;
        Ok(())
    }

    pub fn cleanup_state(self) {
        let _ = fs::remove_file(&self.state_path);
    }
}
