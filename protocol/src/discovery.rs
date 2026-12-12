use crate::constants::{MAGIC_DISCOVERY, MAX_DISCOVERY_PACKET, PROTOCOL_VERSION};
use crate::{ProtocolError, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Windows,
    Android,
    Linux,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryBeacon {
    pub proto_ver: u16,
    pub device_id: Uuid,
    pub device_name: String,
    pub platform: Platform,
    pub tcp_port: u16,
    pub cert_fingerprint: [u8; 32],
    pub reply_requested: bool,
}

pub fn encode_beacon(beacon: &DiscoveryBeacon) -> Result<Vec<u8>> {
    let payload = bincode::serialize(beacon)?;
    let total = MAGIC_DISCOVERY.len() + payload.len();
    if total > MAX_DISCOVERY_PACKET {
        return Err(ProtocolError::FrameTooLarge(total));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(MAGIC_DISCOVERY);
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_beacon(bytes: &[u8]) -> Result<DiscoveryBeacon> {
    if bytes.len() > MAX_DISCOVERY_PACKET {
        return Err(ProtocolError::FrameTooLarge(bytes.len()));
    }
    if bytes.len() < MAGIC_DISCOVERY.len() || &bytes[..4] != MAGIC_DISCOVERY {
        return Err(ProtocolError::InvalidMagic);
    }
    use bincode::Options;
    let beacon: DiscoveryBeacon = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(MAX_DISCOVERY_PACKET as u64)
        .deserialize(&bytes[4..])?;
    if beacon.proto_ver != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion(beacon.proto_ver));
    }
    Ok(beacon)
}
