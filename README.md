# LinkJet

Ultra-fast, lightweight 2-device local LAN file transfer between **Windows** and **Android**.

## Monorepo Layout
- `protocol/` — Wire specification (`SPEC.md`) and shared packet framing (`linkjet-protocol`).
- `core/` — Pure Rust transfer engine (`linkjet-core`): <1s gateway + UDP auto-discovery, TLS 1.3 TOFU + 4-digit PIN pairing, 4-stream parallel TCP chunked transfer, auto-resume, DSCP `CS1` + RTT-adaptive bandwidth pacing, and UniFFI bindings.
- `windows-app/` — Pure Rust headless System Tray daemon (`linkjet.exe`), `Ctrl+Alt+L` hotkey, `HKCU` Right-Click `"Send via LinkJet"`, native Win32 PIN dialog & Windows Toast notifications.
- `android-app/` — Native Kotlin + Jetpack Compose app, Foreground Service with Wi-Fi `Network` socket binding, SAF staging commit bridge, and Direct Share Target.

## CI/CD Artifacts
Every push to `main` builds and uploads:
- `LinkJet-Windows-x64.exe`
- `LinkJet-Android-release.apk`
