# LinkJet Wire Protocol Specification (v1)

## 1. Transport & Ports
- **UDP Discovery Port:** `48555`
- **TCP TLS Control & Parallel Data Port:** `48556`
- **Protocol Version:** `1`

## 2. Discovery Beacon (UDP `48555`)
Each UDP datagram has:
- `4 bytes`: Magic `LJ01` (`[0x4C, 0x4A, 0x30, 0x31]`)
- `N bytes`: `bincode`-serialized `DiscoveryBeacon` (max 1400 bytes to avoid IP fragmentation)

Targets probed simultaneously on startup, network change, and transfer trigger:
1. Active Wi-Fi/Hotspot Default Gateway IP (`unicast UDP`)
2. Active interface subnet broadcast (e.g., `192.168.137.255`)
3. Limited broadcast `255.255.255.255`
4. Optional mDNS `_linkjet._tcp.local.`

## 3. TCP/TLS Stream Multiplexing (`48556`)
After TLS 1.3 handshake (using persistent self-signed X.509 certificates with SHA-256 TOFU fingerprints), the connecting peer sends a stream preamble:
- `0x01`: Control / Pairing stream -> sequence of `[u32 BE length][bincode ControlMsg]` (max `16 MiB` per frame).
- `0x02`: Data stream -> `[transfer_id: 16 bytes][stream_index: u8]`, followed by chunk frames:
  `[file_id: u32 BE][chunk_index: u32 BE][payload_len: u32 BE][chunk_blake3: 32 bytes][payload bytes]`.
  End of data stream is signaled by `[file_id = u32::MAX][chunk_index = 0][payload_len = 0][zeros: 32]`.

## 4. 4-Digit PIN Pairing (Strictly 1-to-1)
- Initiator -> `PairRequest { device_id, device_name, platform, nonce_a }`
- Receiver -> displays 4-digit PIN -> `PairChallenge { session_id, nonce_b }`
- Initiator -> `PairVerify { session_id, hmac_proof }` where `hmac_proof = HMAC-SHA256(PIN || nonce_a || nonce_b, initiator_fp || receiver_fp)`
- Receiver -> verifies proof (max 3 failures -> 30s lockout) -> `PairResult { accepted, reason }`

## 5. Parallel Transfer & Auto-Resume
- `DEFAULT_STREAMS = 4`
- `CHUNK_SIZE = 1_048_576` (1 MiB)
- `SOCKET_BUFFER_SIZE = 2_097_152` (2 MiB)
- `TransferOffer` includes `quick_hash = BLAKE3(le_u64(size) || first_64KB)` for instant resume matching without pre-hashing multi-GB files.
- `TransferAccept` returns `Vec<FileResumeState>` with completed chunk bitmaps.
- After all chunks of a file arrive, Sender sends `FileTrailer { file_id, full_blake3 }` on Control Stream.
- RTT `Ping(u64)` / `Pong(u64)` frames run every `250ms` on Control Stream for adaptive bandwidth pacing.
