pub mod constants;
pub mod discovery;
pub mod pairing;
pub mod transfer;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("invalid discovery magic header")]
    InvalidMagic,
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),
    #[error("frame exceeds maximum allowed size ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("malformed frame header")]
    MalformedHeader,
    #[error("serialization error: {0}")]
    Codec(#[from] bincode::Error),
}

pub type Result<T> = std::result::Result<T, ProtocolError>;
