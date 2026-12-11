# LinkJet Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the complete `LinkJet` cross-platform LAN file transfer monorepo (`protocol/`, `core/`, `windows-app/`, `android-app/`) and green GitHub Actions CI/CD pipelines producing signed Windows `.exe` and Android `.apk` artifacts on `sumit0879-dev/linkjet`.

**Architecture:** A shared Pure Rust `linkjet-core` library sits atop `linkjet-protocol`, handling <1s gateway+UDP/mDNS discovery, 4-digit PIN TLS 1.3 TOFU pairing, 4-stream parallel TCP chunked transfer with byte/chunk auto-resume, DSCP CS1 QoS, and RTT-adaptive ~82% bandwidth pacing. Windows runs a pure-Rust headless Win32 tray daemon; Android wraps `linkjet-core` via UniFFI in Kotlin with a lightweight Foreground Service, SAF staging commit bridge, and Direct Share Target.

**Tech Stack:** Rust (`tokio`, `rustls`, `rcgen`, `socket2`, `blake3`, `hmac`, `sha2`, `serde`, `bincode`, `uniffi`, `windows`, `tray-icon`), Kotlin (Jetpack Compose, `ShortcutManagerCompat`, SAF `DocumentFile`), Gradle KTS, `cargo-ndk`, GitHub Actions.

**Spec:** [`docs/superpowers/specs/2026-12-11-linkjet-design.md`](../specs/2026-12-11-linkjet-design.md)

## Global Constraints
- Strictly 2-device 1-to-1 trust (`Option<TrustedPeer>`) with explicit Unpair support; zero router/WAN/mobile-data usage.
- Discovery ports: UDP `48555`, TCP `48556` (single listening port with `0x01` Control / `0x02` Data stream preamble).
- Chunk size `1_048_576` bytes (1 MB), socket buffers `2_097_152` bytes (2 MB), `DEFAULT_STREAMS = 4`, DSCP `0x20` (`CS1`), pacing headroom ~80–85% (`0.82 * B_est`).
- Save destination is NEVER hardcoded silently: user selects folder on setup/settings (`save_dir: Option<PathBuf>`) and toggles `use_linkjet_subfolder: bool`.
- Windows app is 100% Pure Rust (NO Tauri, NO WebView), global hotkey `Ctrl+Alt+L`, `HKCU` `"Send via LinkJet"` context menu.
- All `.exe` and `.apk` builds run ONLY on GitHub Actions CI (`sumit0879-dev/linkjet`, Public repo).

## Review Focus
- **Path traversal & Windows reserved filenames:** Receiving a crafted `rel_path` like `../../Startup/evil.bat` or `CON`/`NUL` must be sanitized/rejected before touching disk (`Task 4`).
- **4-digit PIN brute-force & lockout:** More than 3 wrong PIN proofs in a pairing session must lock out pairing for 30s and never persist trust (`Task 2`).
- **Auto-resume across dropped connections / changed hotspot IP:** Re-offering the same file `(rel_path, size, quick_hash)` after mid-transfer disconnect must skip completed chunks in `.linkjet-state` and pass full-file BLAKE3 verification (`Task 5`).
- **Explorer multi-select IPC race:** Selecting 10 files and clicking `"Send via LinkJet"` spawns 10 processes simultaneously; Named Pipe IPC + 250ms debouncer must merge them into 1 `TransferOffer` (`Task 6`).
- **Android Wi-Fi + Cellular split routing & SAF staging commit:** Sockets must bind via `Network.bindSocket(fd)` when Mobile Data is active, and staging files in `filesDir/staging/` must commit cleanly to SAF without leaving orphan temp files (`Task 7`).

---

### Task 1: Monorepo Workspace & `protocol/` Crate + Wire Spec

**Files:**
- Create: `Cargo.toml`, `.gitignore`
- Create: `protocol/Cargo.toml`, `protocol/SPEC.md`, `protocol/src/lib.rs`, `protocol/src/constants.rs`, `protocol/src/discovery.rs`, `protocol/src/pairing.rs`, `protocol/src/transfer.rs`
- Test: `protocol/tests/wire_roundtrip.rs`

**Interfaces:**
- Produces: `linkjet_protocol::{constants::*, discovery::DiscoveryBeacon, pairing::*, transfer::*}` and `encode_frame` / `decode_frame`.

- [ ] **Step 1:** Initialize git repository, create public GitHub repo `sumit0879-dev/linkjet` via `gh repo create`, and write root `Cargo.toml` + `.gitignore`.
- [ ] **Step 2:** Write failing roundtrip tests in `protocol/tests/wire_roundtrip.rs` for `DiscoveryBeacon` (magic `b"LJ01"`), `PairRequest`/`PairChallenge`/`PairVerify`/`PairResult`, and `TransferOffer`/`TransferAccept`/`FileTrailer`/`ControlMsg` framing.
- [ ] **Step 3:** Run `cargo test -p linkjet-protocol` (via CI or syntax check) — wait, since builds run on GitHub Actions, verify carefully or run CI after Phase 1 core! (Note: User requested builds/CI run on GitHub Actions; we still write clean TDD tests verified in GitHub Actions `test-core` job).
- [ ] **Step 4:** Implement `protocol/SPEC.md` and all `protocol/src/*.rs` modules with `serde` + length-prefixed framing (`u32` big-endian length + `bincode` payload, capped at `MAX_CONTROL_FRAME = 16 MiB`).
- [ ] **Step 5:** Commit Task 1.

---

### Task 2: `core/` Config, TLS 1.3 TOFU Crypto & 4-Digit PIN Pairing

**Files:**
- Create: `core/Cargo.toml`, `core/src/lib.rs`, `core/src/config.rs`, `core/src/crypto.rs`
- Test: `core/tests/pairing_crypto.rs`

**Interfaces:**
- Consumes: `linkjet_protocol::pairing::*`
- Produces: `DeviceIdentity` (`cert_der`, `key_der`, `fingerprint: [u8; 32]`), `AppConfig` (`device_id`, `device_name`, `save_dir: Option<PathBuf>`, `use_linkjet_subfolder: bool`, `trusted_peer: Option<TrustedPeer>`), `TlsConfigPair`, `PairingSession` (`compute_proof`, `verify_proof` with 3-attempt 30s lockout).

- [ ] **Step 1:** Write tests in `core/tests/pairing_crypto.rs`: cert fingerprint stability across reloads, `compute_proof` matching `verify_proof` for valid 4-digit PIN, failing for wrong PIN, and triggering 30s lockout on the 4th attempt (Review Focus #2).
- [ ] **Step 2:** Implement `config.rs` (atomic JSON save/load + `unpair()`) and `crypto.rs` (`rcgen` self-signed cert, `rustls` custom TOFU verifier extracting peer SHA-256 fingerprint, HMAC-SHA256 PIN proof & rate limiter).
- [ ] **Step 3:** Commit Task 2.

---

### Task 3: `core/` <1s Auto-Discovery & Network Interface / Android Binder

**Files:**
- Create: `core/src/net_utils.rs`, `core/src/discovery.rs`
- Test: `core/tests/discovery_loopback.rs`

**Interfaces:**
- Consumes: `linkjet_protocol::discovery::DiscoveryBeacon`
- Produces: `NetworkHooks` trait (`bind_socket_fd(&self, fd: i32) -> Result<()>`), `enumerate_lan_targets() -> Vec<LanTarget>` (local IP, subnet broadcast, default gateway IP), `DiscoveryService` (`trigger_probe()`, peer event stream).

- [ ] **Step 1:** Write tests in `core/tests/discovery_loopback.rs` verifying two local `DiscoveryService` instances on loopback/ephemeral UDP ports exchange beacons and emit `PeerDiscovered` in <500ms, plus `DiscoveryBeacon` ignores self `device_id`.
- [ ] **Step 2:** Implement `net_utils.rs` (cross-platform interface & default gateway detection for Windows/Linux/Android + `NetworkHooks` fd binding) and `discovery.rs` (simultaneous Gateway unicast + subnet/global UDP broadcast + reply-on-request + optional mDNS responder).
- [ ] **Step 3:** Commit Task 3.

---

### Task 4: `core/` Smart Bandwidth Pacer, QoS & Safe Storage / Resume State

**Files:**
- Create: `core/src/pacing.rs`, `core/src/storage.rs`, `core/src/transfer/state.rs`
- Test: `core/tests/storage_and_pacing.rs`

**Interfaces:**
- Produces: `BandwidthPacer` (`acquire(bytes: usize).await`, `record_rtt(rtt: Duration)`), `apply_qos_and_buffers(sock: &socket2::Socket, is_data: bool)`, `sanitize_rel_path(&str) -> Result<PathBuf>`, `resolve_unique_path(base: &Path, rel: &Path, use_subfolder: bool) -> PathBuf`, `StorageProvider` trait, `TransferStateStore` (chunk bitmap + `.linkjet-part`).

- [ ] **Step 1:** Write tests in `core/tests/storage_and_pacing.rs`:
  - Path traversal rejection (`../`, `\..\`, absolute paths, Windows reserved names `CON`, `NUL`, `COM1`) (Review Focus #1).
  - Collision renaming (`photo.jpg` -> `photo (1).jpg` -> `photo (2).jpg`) and `use_linkjet_subfolder` ON vs OFF path resolution.
  - `BandwidthPacer` multiplicative backoff when `rtt > baseline + 15ms` and steady recovery when RTT normalizes.
- [ ] **Step 2:** Implement `pacing.rs`, `storage.rs`, and `transfer/state.rs`.
- [ ] **Step 3:** Commit Task 4.

---

### Task 5: `core/` Parallel Multi-Stream Transfer Engine & UniFFI API

**Files:**
- Create: `core/src/transfer/mod.rs`, `core/src/transfer/sender.rs`, `core/src/transfer/receiver.rs`, `core/src/ffi.rs`
- Modify: `core/src/lib.rs`
- Test: `core/tests/transfer_e2e.rs`

**Interfaces:**
- Consumes: `crypto`, `discovery`, `pacing`, `storage`, `transfer::state`
- Produces: `LinkJetEngine` (start/stop, `set_save_dir`, `set_use_subfolder`, `pair_with_peer`, `submit_pair_pin`, `unpair`, `send_paths`, `recent_transfers`), UniFFI `#[uniffi::export]` bindings + `EngineEventListener` callback interface.

- [ ] **Step 1:** Write end-to-end integration tests in `core/tests/transfer_e2e.rs`:
  - Full TLS pairing + 4-stream parallel transfer of multi-MB files + directory tree (`folder/sub/file.bin`) verifying byte-exact BLAKE3 match.
  - Mid-transfer abort after 50% chunks -> restart `send_paths` -> verify `.linkjet-state` skips already-received chunks and finishes with intact file (Review Focus #3).
  - Unconfigured `save_dir` returns `DestinationNotConfigured` cleanly without hanging.
- [ ] **Step 2:** Implement `sender.rs`, `receiver.rs` (single-port `0x01`/`0x02` multiplexer + RTT ping loop), FIFO send queue in `transfer/mod.rs`, and UniFFI exports in `ffi.rs`.
- [ ] **Step 3:** Commit Task 5.

---

### Task 6: `windows-app/` Pure Rust Headless Tray Daemon

**Files:**
- Create: `windows-app/Cargo.toml`, `windows-app/build.rs`, `windows-app/res/linkjet.ico`, `windows-app/src/main.rs`, `windows-app/src/tray.rs`, `windows-app/src/ipc.rs`, `windows-app/src/hotkey.rs`, `windows-app/src/context_menu.rs`, `windows-app/src/pairing_ui.rs`, `windows-app/src/notify.rs`
- Test: `windows-app/src/ipc.rs` (unit test for 250ms path batching logic, runnable cross-platform or on windows CI)

**Interfaces:**
- Consumes: `linkjet_core::LinkJetEngine`
- Produces: Standalone headless `linkjet.exe` (subsystem `windows`, no console popup, no Tauri/WebView).

- [ ] **Step 1:** Implement `ipc.rs` (Named Pipe `\\.\pipe\LinkJetIPC` + 250ms debounce batcher with unit test for batch merging — Review Focus #4).
- [ ] **Step 2:** Implement `context_menu.rs` (`HKCU\Software\Classes\*\shell\LinkJetSend` & `Directory\shell\LinkJetSend` + autostart `HKCU\...\Run`), `hotkey.rs` (`Ctrl+Alt+L` + Shell COM selected files reader), `notify.rs` (WinRT Toast notifications), and `pairing_ui.rs` (pure Win32 4-digit PIN display/input dialog + `IFileOpenDialog` folder picker).
- [ ] **Step 3:** Implement `tray.rs` + `main.rs` tying `LinkJetEngine` events to Toast notifications, tray status, folder picker, `"Save inside LinkJet subfolder"` toggle, `"Pair / Unpair"` action, and `--send <path>` CLI IPC forwarding.
- [ ] **Step 4:** Commit Task 6.

---

### Task 7: `android-app/` Native Kotlin + UniFFI + Direct Share + Foreground Service

**Files:**
- Create: `android-app/build.gradle.kts`, `android-app/settings.gradle.kts`, `android-app/gradle.properties`, `android-app/gradle/wrapper/...`
- Create: `android-app/app/build.gradle.kts`, `android-app/app/src/main/AndroidManifest.xml`, `android-app/app/src/main/res/xml/shortcuts.xml`, `android-app/app/src/main/res/values/strings.xml`
- Create: `android-app/app/src/main/java/com/linkjet/app/LinkJetApp.kt`, `MainActivity.kt`, `ShareActivity.kt`, `service/LinkJetForegroundService.kt`, `storage/AndroidStorageBridge.kt`, `share/DirectShareManager.kt`

**Interfaces:**
- Consumes: UniFFI generated `uniffi.linkjet_core.*` Kotlin bindings + `liblinkjet_core.so`.
- Produces: Signed release `LinkJet-Android-release.apk` with Single-Screen Dashboard, Direct Share Target, SAF storage bridge, Wi-Fi `Network` socket binding, and heads-up PIN notification.

- [ ] **Step 1:** Scaffold Gradle KTS Android project (`com.linkjet.app`, minSdk 26, targetSdk 35, Compose BOM, `androidx.core:core-ktx`, `androidx.documentfile`) with release keystore configuration reading `keystore.properties` / env vars.
- [ ] **Step 2:** Implement `LinkJetForegroundService.kt` (Wi-Fi `ConnectivityManager.NetworkCallback` socket binder, engine lifecycle, persistent silent listener notification + high-priority heads-up notification for incoming 4-digit PIN & file received).
- [ ] **Step 3:** Implement `AndroidStorageBridge.kt` (SAF `DocumentFile` directory resolution, `filesDir/staging/` handoff, zero-copy `FileChannel`/stream commit into SAF URI with collision renaming + cleanup — Review Focus #5).
- [ ] **Step 4:** Implement `DirectShareManager.kt` + `ShareActivity.kt` (`ACTION_SEND` / `ACTION_SEND_MULTIPLE` URI stream reader -> staging/FD -> `LinkJetEngine.sendPaths`) and `MainActivity.kt` (Single-Screen Status Dashboard: Paired Laptop card, Pair/Unpair + PIN dialog, Listener ON/OFF toggle, Save Folder picker, Subfolder ON/OFF toggle, Recent Transfers).
- [ ] **Step 5:** Commit Task 7.

---

### Task 8: GitHub Actions CI/CD & Iterative Green Build Verification

**Files:**
- Create: `.github/workflows/ci-build.yml`

- [ ] **Step 1:** Write `.github/workflows/ci-build.yml` with `test-core` (`ubuntu-latest` + `windows-latest`), `build-windows` (`windows-latest`, `LinkJet-Windows-x64.exe`), and `build-android` (`ubuntu-latest`, `cargo-ndk` for `arm64-v8a`/`armeabi-v7a`/`x86_64`, `uniffi-bindgen` Kotlin generation, auto-generated `keytool` release keystore, `./gradlew assembleRelease`, upload `LinkJet-Android-release.apk`).
- [ ] **Step 2:** Push to `origin main` on `sumit0879-dev/linkjet`, watch `gh run watch`, inspect any failing logs with `gh run view --log-failed`, fix issues, and repeat until ALL 3 jobs pass green and both `.exe` and `.apk` artifacts are produced.

---

## Self-Review Check
- **Spec coverage:** All spec sections (2-device LAN, <1s gateway+UDP/mDNS discovery, 1-to-1 4-digit PIN TLS pairing + Unpair, 4-stream parallel TCP + 2MB buffers + BLAKE3 trailer + `.linkjet-state` resume, DSCP + ~82% RTT pacer, user-selected save folder + subfolder toggle, Windows pure-Rust tray + `HKCU` context menu + `Ctrl+Alt+L` + Toasts, Android Kotlin + UniFFI + Foreground Service + SAF staging + Direct Share Target + Dashboard, CI-only `.exe`/`.apk` builds) map directly to Tasks 1–8.
- **Type & signature consistency:** Port numbers (`48555`/`48556`), chunk/buffer sizes (`1 MB` / `2 MB`), `LinkJetEngine` methods, `StorageProvider`, and `NetworkHooks` match across spec and plan.
- **Review Focus coverage:** All 5 high-risk failure modes have dedicated tests/guards in their owning tasks (Tasks 2, 4, 5, 6, 7).
