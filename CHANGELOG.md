# OUTPOST Launcher — Changelog

All notable changes for **OUTPOST Launcher** are documented below in semantic version order (newest first), matching the workspace version in `Cargo.toml`.

---

## [0.1.0] — 2027-01-02

### Added
- **Native Windows Desktop Launcher (`launcher/src-tauri/`):**
  - Built with Rust + Bevy `0.20.1` featuring a custom frameless titlebar, collapsible sidebar, Play, Accounts, Installations, Settings, Logs & Diagnostics, About, and Changelog views.
  - Built-in theme presets (`OUTPOST Dark`, `Midnight`, `Forest`, `Obsidian`, `Minimal`), keyboard focus navigation, toast notifications, and confirmation dialogs.
- **Native Windows GUI & Zero-Console Launch:**
  - Enabled `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` so double-clicking `outpost-launcher.exe` launches directly with no background terminal window.
  - Added `CREATE_NO_WINDOW` to Windows `clip.exe` and `powershell.exe` helper invocations.
- **Potato-to-Server Adaptive Performance:**
  - Added `RenderPlugin` configuration with `PowerPreference::LowPower`, `WgpuSettingsPriority::WebGPU`, and `Msaa::Off` on the 2D UI camera for broad compatibility on integrated and older GPUs.
  - Automatic low-spec scaling (`<= 4` CPU threads): enables `reduced_motion`, uses deeper low-power idle polling (`750 ms` / `2000 ms`), decodes backgrounds sequentially on a single thread, downscales them to `640×360` (~4.4× less VRAM), and limits Tokio workers to `1` on dual-core PCs.
  - High-end / server PCs (`> 4` CPU threads): parallel full-resolution background decoding, full animations, and responsive reactive polling.
- **Fast Non-Blocking Startup:**
  - Added `OutpostLauncherState::init_fast()` so Java runtime detection runs asynchronously after window creation instead of blocking frame 1.
  - Decodes only essential chrome icons (`~95 KB`) synchronously; skips decoding the unused splash image; decodes background images off the main thread.
- **Offline-First Core (`crates/launcher-core/`):**
  - Local `.minecraft` discovery, cached `version_manifest_v2.json` catalogue, SHA-1 verified atomic downloads, installation integrity inspection, and JVM launch command builder.
  - Safe Eclipse Temurin Java runtime manager with Adoptium API v3 LTS downloads, SHA-256 verification, staged replacement, and backup rollback.
  - Isolated development-only Offline Profiles behind the opt-in `dev-offline-profiles` Cargo feature (disabled in standard release builds).
- **Isolated Microsoft Authentication (`crates/authentication/`):**
  - Preserved Microsoft OAuth 2.0 + PKCE (`S256`), OIDC RS256/JWKS verification, Xbox Live / XSTS / Minecraft Services, and Windows Credential Manager token storage (disabled by default in offline-first mode).
- **Single-File Windows Installer (`dist/OUTPOST-Launcher-Setup-0.1.0-x64.exe`):**
  - Self-contained Inno Setup 6.7.3 package (`22.18 MB`) with auto Dark/Light theme (`WizardStyle=modern dynamic`), mandatory Terms & Conditions acceptance, install directory picker, Desktop & Start Menu & Startup shortcut options, full installation, and built-in uninstaller.
  - Preserves user data in `%APPDATA%\.minecraft` on uninstall and prompts before removing `%APPDATA%\.outpost`.

### Changed
- **Release Optimization Profile (`Cargo.toml`):** Upgraded `[profile.release]` to `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, and `panic = "abort"`, reducing `outpost-launcher.exe` from `91.38 MB` to `67.21 MB` (`-26.4%`).
- **Repository Cleanup:**
  - Removed unused `target/` directory (`~10.83 GB`; Cargo builds strictly into `../OUTPOST-BUILD` via `.cargo/config.toml`).
  - Removed empty legacy `worlds/` directory and obsolete non-launcher documentation (`docs/protocol/`, legacy `JAVA_779_*` docs, and `PHASE_6_*` docs).
  - Removed unrelated legacy engine/protocol entries from `CHANGELOG.md` and aligned versioning to `0.1.0`.
