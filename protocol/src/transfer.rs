use crate::constants::{CHUNK_SIZE, MAX_CONTROL_FRAME};
use crate::pairing::{PairChallenge, PairRequest, PairResult, PairVerify};
use crate::{ProtocolError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    pub file_id: u32,
    pub rel_path: String,
    pub size: u64,
    pub chunk_size: u32,
    pub total_chunks: u32,
    pub quick_hash: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileResumeState {
    pub file_id: u32,
    pub completed_bitmap: Vec<u8>,
}

impl FileResumeState {
    pub fn new_empty(file_id: u32, total_chunks: u32) -> Self {
        let len = (total_chunks as usize).div_ceil(8);
        Self {
            file_id,
            completed_bitmap: vec![0u8; len],
        }
    }

    pub fn is_completed(&self, chunk_index: u32) -> bool {
        let byte_idx = (chunk_index as usize) / 8;
        let bit_idx = (chunk_index as usize) % 8;
        self.completed_bitmap
            .get(byte_idx)
            .map(|b| (b & (1 << bit_idx)) != 0)
            .unwrap_or(false)
    }

    pub fn mark_completed(&mut self, chunk_index: u32) {
        let byte_idx = (chunk_index as usize) / 8;
        let bit_idx = (chunk_index as usize) % 8;
        if byte_idx >= self.completed_bitmap.len() {
            self.completed_bitmap.resize(byte_idx + 1, 0);
        }
        self.completed_bitmap[byte_idx] |= 1 << bit_idx;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferOffer {
    pub transfer_id: [u8; 16],
    pub total_bytes: u64,
    pub files: Vec<FileMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferAccept {
    pub transfer_id: [u8; 16],
    pub resume_states: Vec<FileResumeState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    UntrustedPeer,
    DestinationNotConfigured,
    UserCancelled,
    ProtocolError(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlMsg {
    PairRequest(PairRequest),
    PairChallenge(PairChallenge),
    PairVerify(PairVerify),
    PairResult(PairResult),
    TransferOffer(TransferOffer),
    TransferAccept(TransferAccept),
    TransferRejected {
        transfer_id: [u8; 16],
        reason: RejectReason,
    },
    FileTrailer {
        transfer_id: [u8; 16],
        file_id: u32,
        full_blake3: [u8; 32],
    },
    FileCommitted {
        transfer_id: [u8; 16],
        file_id: u32,
    },
    TransferComplete {
        transfer_id: [u8; 16],
    },
    TransferCancelled {
        transfer_id: [u8; 16],
    },
    TransferFailed {
        transfer_id: [u8; 16],
        reason: String,
    },
    ProgressAck {
        transfer_id: [u8; 16],
        bytes_received: u64,
    },
    Ping(u64),
    Pong(u64),
}

pub fn encode_control_frame(msg: &ControlMsg) -> Result<Vec<u8>> {
    let payload = bincode::serialize(msg)?;
    if payload.len() > MAX_CONTROL_FRAME {
        return Err(ProtocolError::FrameTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_control_frame(payload: &[u8]) -> Result<ControlMsg> {
    if payload.len() > MAX_CONTROL_FRAME {
        return Err(ProtocolError::FrameTooLarge(payload.len()));
    }
    use bincode::Options;
    Ok(bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(MAX_CONTROL_FRAME as u64)
        .deserialize(payload)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkHeader {
    pub file_id: u32,
    pub chunk_index: u32,
    pub payload_len: u32,
    pub chunk_blake3: [u8; 32],
}

impl ChunkHeader {
    pub const WIRE_SIZE: usize = 44;
    pub const EOF_FILE_ID: u32 = u32::MAX;

    pub fn eof() -> Self {
        Self {
            file_id: Self::EOF_FILE_ID,
            chunk_index: 0,
            payload_len: 0,
            chunk_blake3: [0u8; 32],
        }
    }

    pub fn is_eof(&self) -> bool {
        self.file_id == Self::EOF_FILE_ID
    }
}

pub fn encode_chunk_header(hdr: &ChunkHeader) -> [u8; ChunkHeader::WIRE_SIZE] {
    let mut buf = [0u8; ChunkHeader::WIRE_SIZE];
    buf[0..4].copy_from_slice(&hdr.file_id.to_be_bytes());
    buf[4..8].copy_from_slice(&hdr.chunk_index.to_be_bytes());
    buf[8..12].copy_from_slice(&hdr.payload_len.to_be_bytes());
    buf[12..44].copy_from_slice(&hdr.chunk_blake3);
    buf
}

pub fn decode_chunk_header(buf: &[u8]) -> Result<ChunkHeader> {
    if buf.len() != ChunkHeader::WIRE_SIZE {
        return Err(ProtocolError::MalformedHeader);
    }
    let file_id = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let chunk_index = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let payload_len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    if payload_len as usize > CHUNK_SIZE {
        return Err(ProtocolError::FrameTooLarge(payload_len as usize));
    }
    let mut chunk_blake3 = [0u8; 32];
    chunk_blake3.copy_from_slice(&buf[12..44]);
    Ok(ChunkHeader {
        file_id,
        chunk_index,
        payload_len,
        chunk_blake3,
    })
}
