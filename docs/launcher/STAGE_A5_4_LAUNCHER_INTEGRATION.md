# Stage A.5.4 — Launcher Integration & Game Process Management

**Branch:** `stage-a5-4-launcher-integration`  
**Base:** `a5-3-bevy-client-ui-integration-stable` (`96bdfc2bca7a6dc8a59ab288a7e849544662ab8a`)  
**Target Platform:** Windows 11 (x64)

---

## 1. Architecture & Technology Decision

- **Selected Technology:** Native Rust (`outpost-launcher` in `launcher/src-tauri/` + `outpost-launcher-core` in `crates/launcher-core/`) using Bevy UI (`DefaultPlugins`) + standard library `std::process::Command` + loopback TCP IPC.
- **Reasoning:** Zero webview/Electron runtime, zero new external dependencies, independent OS process boundary from `outpost-client`, and both GUI and headless CLI (`--check`, `--headless-launch`) modes.

## 2. Core Subsystems (`crates/launcher-core`)

- **Installation Discovery (`discovery.rs`):** `discover_installation` and `validate_installation_dir` locate and canonicalize `outpost-client.exe` (supporting spaces & Unicode paths, configurable `install_dir`, and side-by-side packaged layout; never hardcoding developer workspace paths).
- **Persistent Settings & Profiles (`config.rs`):** Versioned (`config_version = 1`) `PersistentLauncherConfig` with atomic `.tmp` + rename save, safe recovery from corrupt/outdated JSON, independent `GameProfileConfig` entries (`create_profile`, `select_profile`, `delete_profile`), and an explicit launch-argument allowlist (`--world`, `--singleplayer`).
- **Diagnostics & Crash Handling (`diagnostics.rs`):** `DiagnosticsManager` writes separate timestamped `launcher-*.log` and `game-*.log` files, enforces bounded retention (`MAX_LOG_FILES_RETAINED = 10`, `MAX_LOG_FILE_BYTES = 2 MiB`), redacts secrets (`access_token`, `refresh_token`, `OUTPOST_IPC_TOKEN`, `OUTPOST_MS_CLIENT_ID`), and generates `CrashReport` via `analyze_crash_log` without deleting worlds or auto-restarting in loops.
- **Secure Local IPC & Readiness Handshake (`ipc.rs`, `crates/engine/src/launcher_ipc.rs`):**
  - Loopback-only (`127.0.0.1:0`) with a per-launch 128-bit session token (`OUTPOST_IPC_ADDR`, `OUTPOST_IPC_TOKEN` passed via environment variables), bounded line length (`4096` bytes), and bounded queue (`64`).
  - Reports 5 genuine readiness stages: `ProcessCreated` → `ProcessInitialized` → `BevyInitialized` → `UiReady` → `ReadyForInteraction`.
  - Supports authenticated `ShutdownRequest` from launcher to client without blocking Bevy's main thread.
- **Process Lifecycle (`process.rs`):** `GameProcessManager` tracks `NotInstalled`, `Ready`, `Starting`, `Running`, `Stopping`, `Exited`, `Crashed`, `Error`; prevents duplicate launches; captures stdout/stderr; persists `active_game.json` for stale-PID awareness; and only ever kills its own owned `Child` handle.

## 3. Build & Run Instructions

```powershell
# Build launcher and client (debug or release)
cargo build -p outpost-launcher -p outpost-client

# Verify installation discovery
cargo run -p outpost-launcher -- --check

# Launch native desktop launcher
cargo run -p outpost-launcher

# Package standalone Windows x64 distribution
.\scripts\package_windows.ps1
```

## 4. Test Results & Limitations

- **Verified:** All unit and integration tests in `crates/launcher-core/tests/launcher_integration.rs` (installation discovery, Unicode/spaces, config/profiles, secret redaction, log retention, IPC handshake/security, process lifecycle/crash/stale recovery) plus `outpost-launcher --check` and packaged release build.
- **Limitations:** Interactive graphical window click-through in this CLI session is not automated; manual graphical verification steps are documented for Windows 11 desktop execution.
