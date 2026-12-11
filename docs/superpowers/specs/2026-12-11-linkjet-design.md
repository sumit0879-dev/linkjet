# LinkJet — Architecture & Protocol Design Specification

**Date:** 2026-12-11  
**Target Repo:** `sumit0879-dev/linkjet` (Public GitHub Monorepo)  
**Platforms:** Windows (Pure Rust Headless Tray Daemon) + Android (Kotlin + Rust via UniFFI)

---

## 1. Goals, Non-Goals, and Constraints

### Goals
- **2-Device Direct LAN Transfer:** Exactly 1 Windows laptop and 1 Android phone connected over either Phone Hotspot + Laptop Wi-Fi OR Laptop Hotspot + Phone Wi-Fi.
- **Zero Mobile Data & Uninterrupted Internet:** All discovery and transfer traffic stays strictly on the hotspot/Wi-Fi LAN subnet; cellular data is never used and existing internet browsing/gaming latency remains unaffected.
- **< 1 Second Auto-Discovery:** Automatic peer detection via Default Gateway probing + UDP subnet/global broadcast + mDNS fallback.
- **Always-Ready Peer-to-Peer:** Both apps listen continuously in the background; no manual "Send/Receive" mode switch. Initiating share makes that device the Sender and the peer the Receiver.
- **One-Time 4-Digit PIN Trust Pairing:** Strictly 1-to-1 pairing (`Option<TrustedPeer>`) using TLS 1.3 with TOFU certificate fingerprint pinning verified by a 4-digit PIN on first connection (with an explicit "Unpair" option on both platforms if a device is replaced). Pairing can be triggered both proactively from the Tray/Dashboard and automatically inline on first transfer. Subsequent transfers from the trusted peer auto-accept with a notification.
- **Zero-Friction Direct Share:**
  - Windows: Right-click `"Send via LinkJet"` (files & folders) + global `Ctrl+Alt+L` hotkey + headless System Tray daemon (NO Tauri / NO WebView).
  - Android: `ACTION_SEND` / `ACTION_SEND_MULTIPLE` + `ShortcutManagerCompat` Direct Share Target + lightweight Foreground Service + single-screen status dashboard.
- **Max Hardware Speed + Auto-Resume + No Bufferbloat:**
  - Parallel multi-stream chunked TCP/TLS sockets (4 streams default), 2 MB socket send/receive buffers, direct disk-to-socket streaming.
  - Chunk-level `.linkjet-state` + `.linkjet-part` auto-resume with fast pre-flight fingerprint (`size + first 64 KB BLAKE3`) and single-pass streaming full-file BLAKE3 trailer verification (no double-reading multi-GB files before byte 1).
  - DSCP `CS1` (`IP_TOS = 0x20`) socket tagging + RTT-adaptive ~82% bandwidth pacer.
  - Concurrent share triggers enqueue into a FIFO queue so parallel streams never compete with each other.
- **User-Controlled Destination & Subfolder Toggle:**
  - Neither platform hardcodes a save path silently; the user picks their destination folder on setup/settings and can change it anytime.
  - Both platforms provide an ON/OFF toggle (`use_linkjet_subfolder`) controlling whether received items go directly into the chosen folder or into `<chosen_folder>/LinkJet/`.
- **Cloud-Only Builds:** All `.exe` and `.apk` artifacts are built exclusively via GitHub Actions CI/CD.

### Non-Goals
- No 3+ device mesh, cloud relay, WAN transfer, or external Wi-Fi router requirement.
- No WebView/Electron/Tauri UI on Windows.

---

## 2. Monorepo Folder Structure

```text
LinkJet/
├── .github/
│   └── workflows/
│       └── ci-build.yml            # Rust tests + Windows .exe + Android .apk (auto-signed)
├── Cargo.toml                      # Rust workspace: protocol, core, windows-app
├── docs/
│   └── superpowers/
│       ├── specs/
│       └── plans/
├── protocol/                       # linkjet-protocol crate + wire spec
│   ├── Cargo.toml
│   ├── SPEC.md
│   └── src/
│       ├── lib.rs
│       ├── constants.rs            # Ports (48555 UDP, 48556 TCP), magic bytes, buffer/chunk sizes
│       ├── discovery.rs            # DiscoveryBeacon, GatewayProbe messages
│       ├── pairing.rs              # PairRequest, PairChallenge, PairVerify, PairResult
│       └── transfer.rs             # ConnRole, TransferOffer, TransferAccept, ChunkHeader, ControlMsg
├── core/                           # linkjet-core crate (shared Pure Rust engine + UniFFI)
│   ├── Cargo.toml
│   ├── build.rs                    # UniFFI scaffolding if needed (proc-macro based)
│   └── src/
│       ├── lib.rs                  # Public LinkJetEngine API + UniFFI exports
│       ├── config.rs               # DeviceConfig, PeerTrustStore, Settings (save_dir, use_subfolder)
│       ├── crypto.rs               # Self-signed X.509 (rcgen), TLS 1.3 (rustls), 4-digit PIN SPAKE/HMAC
│       ├── discovery.rs            # <1s UDP broadcast + Default Gateway probe + mDNS
│       ├── net_utils.rs            # Active LAN interface/gateway enumeration + Android Network binder hook
│       ├── pacing.rs               # RTT-adaptive token bucket (~80-85% link headroom) + DSCP tagging
│       ├── storage.rs              # StorageProvider trait (NativeFS vs Android FD bridge) + path sanitization
│       ├── transfer/
│       │   ├── mod.rs
│       │   ├── sender.rs           # Parallel multi-stream TLS sender + resume offset handling
│       │   ├── receiver.rs         # Single-port multiplexer (Control + Data streams) + .linkjet-part/.linkjet-state
│       │   └── state.rs            # Persistent chunk bitmap & BLAKE3 verification
│       └── tests/                  # Integration tests (loopback transfer, resume, pairing, pacing)
├── windows-app/                    # linkjet-windows crate (100% Pure Rust headless tray daemon)
│   ├── Cargo.toml
│   ├── build.rs                    # Windows icon/manifest embedding
│   └── src/
│       ├── main.rs                 # Single-instance check, Named Pipe IPC server, tray & tokio runtime
│       ├── tray.rs                 # System Tray icon, menu, Save Folder & Subfolder toggle, Autostart
│       ├── ipc.rs                  # \\.\pipe\LinkJetIPC client/server + 250ms Explorer multi-select batcher
│       ├── hotkey.rs               # Global Ctrl+Alt+L listener + Explorer COM selected-files reader
│       ├── context_menu.rs         # HKCU\Software\Classes\*\shell & Directory\shell registration
│       ├── pairing_ui.rs           # Lightweight Win32 native 4-digit PIN display/entry dialog
│       └── notify.rs               # Native Windows Toast notifications
└── android-app/                    # Native Kotlin + Jetpack Compose + Gradle KTS
    ├── build.gradle.kts
    ├── settings.gradle.kts
    ├── gradle.properties
    └── app/
        ├── build.gradle.kts        # APK packaging + CI keystore signing config
        └── src/main/
            ├── AndroidManifest.xml
            ├── res/
            │   └── xml/shortcuts.xml   # Direct Share target category definitions
            └── java/com/linkjet/app/
                ├── LinkJetApp.kt
                ├── MainActivity.kt             # Single-screen status dashboard + SAF picker + PIN dialog
                ├── ShareActivity.kt            # ACTION_SEND / ACTION_SEND_MULTIPLE Direct Share receiver
                ├── service/
                │   └── LinkJetForegroundService.kt  # Always-ready listener + Wi-Fi network binding
                ├── storage/
                │   └── AndroidStorageBridge.kt # SAF DocumentFile -> ParcelFileDescriptor bridge for Rust core
                └── share/
                    └── DirectShareManager.kt   # ShortcutManagerCompat dynamic shortcut publisher
```

---

## 3. Protocol Specification (`protocol/`)

### 3.1 Network Ports & Transport
- **Discovery Port:** UDP `48555` (`SO_REUSEADDR`)
- **Control & Parallel Data Port:** TCP `48556` (TLS 1.3 via `rustls`)
  - Using a single TCP port (`48556`) simplifies Windows Firewall and hotspot NAT traversal.
  - After TLS handshake, the client sends a 1-byte connection preamble:
    - `0x01`: **Control / Pairing Stream** (length-prefixed JSON/bincode control frames)
    - `0x02`: **Data Stream** (`transfer_id: [u8; 16]`, `stream_index: u8`)

### 3.2 Instant Auto-Discovery (< 1 Second)
1. **Trigger Events:** Engine startup, network interface change poll (every 500ms or OS notification), or user share action.
2. **Targets Probed Simultaneously:**
   - Default Gateway IP(s) of active Wi-Fi/Hotspot interfaces (e.g., `192.168.137.1`, `192.168.43.1`, or dynamically discovered OS gateway) via **unicast UDP** to port `48555`.
   - Subnet broadcast address (e.g., `192.168.137.255`) and `255.255.255.255:48555`.
   - mDNS (`_linkjet._udp.local.` / `_linkjet._tcp.local.`) as secondary backup.
3. **Packet (`DiscoveryBeacon`):**
   - Magic: `b"LJ01"` (4 bytes) + JSON/CBOR payload:
     `{ proto_ver: 1, device_id: Uuid, device_name: String, platform: Windows|Android, tcp_port: 48556, cert_fingerprint: [u8; 32], reply_requested: bool }`
4. When a device receives a beacon with `reply_requested: true`, it immediately replies with its own beacon (`reply_requested: false`) directly to the sender's source `SocketAddr` so peer presence is confirmed in one RTT (< 50 ms on LAN).

### 3.3 First-Time 4-Digit PIN Pairing & TLS Trust (Strictly 1-to-1)
1. Every device generates a persistent Ed25519/ECDSA P-256 self-signed X.509 cert on first run and computes its SHA-256 `cert_fingerprint`.
2. TLS 1.3 handshake uses custom certificate verifiers that extract the peer's certificate fingerprint without requiring a public CA.
3. Trust store holds a single paired peer (`trusted_peer: Option<TrustedPeer>`). Both Windows Tray and Android Dashboard expose an "Unpair" action if the user ever replaces or reinstalls on either device. If `cert_fingerprint` matches `trusted_peer`: connection is immediately authorized.
4. If untrusted, pairing can start either proactively ("Pair Device") or inline before a transfer:
   - Initiator sends `PairRequest { device_id, device_name, nonce_a: [u8; 16] }`.
   - Receiver generates a 4-digit PIN (`0000`–`9999`), displays it to the user (Win32 native popup on Windows; high-priority heads-up notification + live Dashboard card if foregrounded on Android, respecting Android 10+ background Activity launch restrictions), and replies `PairChallenge { session_id, nonce_b: [u8; 16] }`.
   - Initiator prompts user to enter the 4-digit PIN, computes `proof = HMAC-SHA256(key = PIN || nonce_a || nonce_b, msg = initiator_fp || receiver_fp)` — **PIN is never sent in plaintext**.
   - Receiver verifies `proof` (max 3 attempts per session before lockout for 30s). On match, both persist `TrustedPeer { device_id, device_name, cert_fingerprint }` and reply `PairResult { accepted: true }`.

### 3.4 Parallel Transfer, Auto-Resume & Integrity
- **Constants:**
  - `DEFAULT_STREAMS = 4`
  - `CHUNK_SIZE = 1_048_576` (1 MB)
  - `SOCKET_BUFFER_SIZE = 2_097_152` (2 MB, within 1–4 MB requirement)
  - `IO_SLICE_SIZE = 262_144` (256 KB streaming slice)
- **Flow (FIFO Transfer Queue + Single-Pass Integrity):**
  1. Engine executes one active `TransferSession` at a time via a sequential FIFO queue so all 4 streams saturate the link cleanly without thrashing disk or pacer.
  2. Sender opens Control Stream (`0x01`), sends `TransferOffer { transfer_id, files: Vec<FileMeta>, total_bytes }`, where `FileMeta` contains `{ file_id: u32, rel_path: String, size: u64, chunk_size: u32, total_chunks: u32, quick_hash: [u8; 32] }` (`quick_hash` = BLAKE3 of `size || first_64KB`, zero startup lag).
  3. Receiver validates `save_dir` is configured. If unset, Receiver immediately replies `TransferRejected { reason: DestinationNotConfigured }` and triggers a notification/prompt asking the user to pick their folder. Otherwise, Receiver resolves `<save_dir>/[LinkJet/]<rel_path>` (sanitizing `rel_path`), checks resume state for matching `(transfer_id | (rel_path, size, quick_hash))`, and returns `TransferAccept { transfer_id, resume_chunks: Vec<FileResumeState> }` containing completed chunk bitmaps.
  4. Sender spawns `4` parallel Data Streams (`0x02`) pulling missing `(file_id, chunk_index)` jobs from a shared atomic work queue while incrementally computing full-file BLAKE3 in memory as chunks are read.
  5. Each chunk frame on a Data Stream:
     `[file_id: u32][chunk_index: u32][payload_len: u32][chunk_blake3: [u8; 32]][payload bytes...]`
  6. Receiver writes payload directly at `chunk_index * chunk_size` into a `.linkjet-part` staging file, verifies `chunk_blake3`, marks the bit in `.linkjet-state`, and sends periodic `ProgressAck` on Control Stream.
  7. Once all chunks of a file are sent, Sender sends `FileTrailer { file_id, full_blake3: [u8; 32] }` on Control Stream. Receiver verifies full-file BLAKE3, commits the file atomically to the final collision-safe path (`name (1).ext` if exists), cleans up `.linkjet-part`/`.linkjet-state`, and emits `FileCompleted`.

### 3.5 Smart Bandwidth Pacing & QoS (No Bufferbloat)
- **Socket QoS:** Every data socket calls `set_tos(0x20)` (DSCP CS1, low-priority background traffic; best-effort ignoring OS permission errors).
- **Adaptive Token-Bucket Pacer:**
  - Shared `Arc<BandwidthPacer>` across the 4 parallel data streams.
  - Control stream measures RTT every `250ms` via `Ping(t_sent)` / `Pong(t_sent)`.
  - Maintains `baseline_rtt` (minimum observed RTT over sliding window) and estimated bottleneck rate `B_est`.
  - Normal pacing rate = `0.82 * B_est` (80–85% link headroom).
  - If `current_rtt - baseline_rtt > 15ms`, pacer multiplicatively reduces rate (`* 0.85`, floor 5 MB/s or 50% capacity) to drain router/hotspot queues; when RTT stays within `+5ms` of baseline, rate smoothly probes upward toward `0.85 * B_est`.

---

## 4. Platform-Specific Details

### 4.1 Windows App (`windows-app/`)
- **Single-Instance & IPC:** Named mutex + Named Pipe `\\.\pipe\LinkJetIPC`. Running `linkjet.exe --send "<path>"` from Explorer Context Menu sends the path over the pipe to the daemon and exits immediately; the daemon debounces incoming `--send` paths over a `250ms` window so multi-file Explorer selection becomes one batch transfer.
- **Global Shortcut (`Ctrl+Alt+L`):** Registered via `RegisterHotKey`. On press, reads currently selected file/folder paths from the active Windows Explorer window via Shell COM (`IShellWindows` -> `IShellBrowser` -> `IFolderView2::SelectedItems`), falling back to a native multi-file picker if Explorer isn't active.
- **Context Menu:** `HKCU\Software\Classes\*\shell\LinkJetSend` and `HKCU\Software\Classes\Directory\shell\LinkJetSend` (no admin required).
- **Headless Tray + Native Dialogs:** System tray menu allows setting/changing Save Folder (`IFileOpenDialog` `FOS_PICKFOLDERS`), toggling `"Save inside LinkJet subfolder"`, viewing paired phone status, toggling context menu & autostart, and quitting. First-time PIN pairing uses a minimal pure-Win32 modal dialog (`<100 KB`).

### 4.2 Android App (`android-app/`)
- **Scoped Storage Compatibility (Builder Call — App-Private Staging + SAF Commit):** Android SAF (`DocumentFile`) lacks atomic `renameTo()` and some OEM `DocumentsProvider` implementations mangle custom extensions (e.g., appending `.bin` to `.linkjet-part`) or trigger premature MediaStore scans. Therefore, Android stages `.linkjet-part` and `.linkjet-state` inside app-private `filesDir/staging/` via fast POSIX `std::fs::File` (giving true atomic resume and zero MediaStore pollution), and once BLAKE3 verification passes, `AndroidStorageBridge` streams/commits the completed file into the user-selected SAF tree URI (`ACTION_OPEN_DOCUMENT_TREE`, resolving `<save_dir>/[LinkJet/]<rel_path>` with collision handling) and deletes the staging file.
- **Wi-Fi / Hotspot Socket Binding:** Kotlin monitors `ConnectivityManager` for the Wi-Fi transport `Network` and provides `bind_socket_fd(fd: i32)` to Rust `core` via UniFFI, ensuring packets route strictly over Wi-Fi/Hotspot LAN even when Mobile Data is active.
- **Direct Share (Outgoing UX):** Sending from Android uses the Native Android Share Sheet (`ShareActivity` handling `ACTION_SEND` / `ACTION_SEND_MULTIPLE`), keeping the Dashboard free of Send/Receive mode buttons. Whenever a laptop is paired, `DirectShareManager` pushes a dynamic shortcut via `ShortcutManagerCompat.pushDynamicShortcut` with category `com.linkjet.app.category.DIRECT_SHARE` so the paired laptop appears at the top of the Android Share Sheet.
- **Single-Screen Dashboard:** Shows Paired Laptop status (online/offline/IP + Pair/Unpair button), Always-Ready Listener ON/OFF toggle (`LinkJetForegroundService`), Destination Folder selector, `"Save in LinkJet subfolder"` ON/OFF toggle, active transfer progress + speed, and recent transfers list.

---

## 5. GitHub Actions CI/CD (`.github/workflows/ci-build.yml`)
- **Job 1 (`test-core`):** `cargo test --workspace --exclude linkjet-windows` on `ubuntu-latest` + `cargo check --workspace` on `windows-latest`.
- **Job 2 (`build-windows`):** `cargo build --release -p linkjet-windows` on `windows-latest` with LTO & symbol stripping; uploads `LinkJet-Windows-x64.exe`.
- **Job 3 (`build-android`):** On `ubuntu-latest`, builds `linkjet-core` for `arm64-v8a`, `armeabi-v7a`, `x86_64` using `cargo-ndk`, generates UniFFI Kotlin bindings, auto-generates a release signing keystore via `keytool` (unless `ANDROID_KEYSTORE_BASE64` secret is provided), builds `assembleRelease`, and uploads `LinkJet-Android-release.apk`.

---

## 6. Decisions Left to Implementation Plan
- Exact UniFFI proc-macro signatures and Kotlin coroutine dispatcher wrappers.
- Exact Win32 dialog resource layout IDs and tray icon embedded bytes.
- Specific unit/integration test cases for discovery, pairing lockout, chunk resume, and pacing backoff.
