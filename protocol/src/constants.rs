pub const PROTOCOL_VERSION: u16 = 1;
pub const MAGIC_DISCOVERY: &[u8; 4] = b"LJ01";

pub const DISCOVERY_UDP_PORT: u16 = 48555;
pub const TRANSFER_TCP_PORT: u16 = 48556;

pub const STREAM_ROLE_CONTROL: u8 = 0x01;
pub const STREAM_ROLE_DATA: u8 = 0x02;

pub const DEFAULT_STREAMS: usize = 4;
pub const CHUNK_SIZE: usize = 1_048_576; // 1 MiB
pub const SOCKET_BUFFER_SIZE: usize = 2_097_152; // 2 MiB (1-4 MiB spec)
pub const IO_SLICE_SIZE: usize = 262_144; // 256 KiB

pub const MAX_CONTROL_FRAME: usize = 16 * 1024 * 1024; // 16 MiB
pub const MAX_DISCOVERY_PACKET: usize = 1400;

/// DSCP CS1 (Low-Priority Data, RFC 4594): DSCP 8 << 2 = 0x20.
pub const DSCP_CS1_TOS: u32 = 0x20;

pub const RTT_PING_INTERVAL_MS: u64 = 250;
pub const PACER_TARGET_HEADROOM: f64 = 0.82;
pub const PACER_MAX_HEADROOM: f64 = 0.85;
pub const PACER_MIN_HEADROOM: f64 = 0.50;
pub const RTT_INFLATION_THRESHOLD_MS: u64 = 15;

pub const PAIR_MAX_ATTEMPTS: u8 = 3;
pub const PAIR_LOCKOUT_SECS: u64 = 30;
