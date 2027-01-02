# Stage A.5.5 — Production Reliability, Launcher Hardening & End-to-End Lifecycle Verification

**Branch:** `stage-a5-5-production-reliability`  
**Base:** `a5-4-launcher-integration-stable` (`7810e6fa6f10255db75b21ce37c822520215a9c0`)  
**Target Platform:** Windows 11 (x64)

---

## 1. Architectural Audit & Hardening Summary

| Area | Finding | Hardening Implemented |
|---|---|---|
| **Process Shutdown** | `request_graceful_shutdown` slept in a 20ms loop on the caller thread | Added non-blocking `begin_graceful_shutdown` (`stopping_deadline` enforced in `poll()`) for Bevy UI; kept `request_graceful_shutdown` for CLI/tests |
| **Readiness Handshake** | No timeout if client hung before IPC; out-of-order/duplicate stages could overwrite `readiness` | Added `DEFAULT_READINESS_TIMEOUT` (30s) + `readiness_timed_out()` and strict monotonic `stage > prev` progression |
| **Process Generation** | No explicit monotonic counter on `GameProcessManager` | Added `launch_generation: u64` incremented on every launch |
| **Config Persistence** | `save()` did not `sync_all()` before rename; `create_profile` allowed duplicate names | Added `File::sync_all()` before atomic rename and case-insensitive `DuplicateProfileName` rejection |
| **Crash Diagnostics** | `CrashReport` lacked launcher/client version, OS, state, and readiness stage | Enriched `CrashReport` with `launcher_version`, `client_version`, `os_info`, `last_process_state`, `last_readiness_stage`, and expanded `redact_secrets` |
| **UI Button Guards** | Repeated clicks on `Play` / `StopGame` were not gated in `handle_launcher_buttons` | Guarded `Play` against `Starting`/`Running`/`Stopping` and `StopGame` against non-running states |

## 2. IPC Security & Readiness Policy

- **Loopback-Only (`127.0.0.1:0`)** with per-launch 128-bit `OUTPOST_IPC_TOKEN` passed via environment variables.
- **4 KiB Line Framing (`MAX_IPC_MESSAGE_BYTES = 4096`)** and bounded queue (`MAX_IPC_QUEUE = 64`) preserved.
- **Monotonic Readiness:** `ProcessCreated` → `ProcessInitialized` → `BevyInitialized` → `UiReady` → `ReadyForInteraction`; duplicates and out-of-order regressions are ignored and logged.
- **Timeout Policy:** `DEFAULT_READINESS_TIMEOUT = 30s` surfaces a clear status warning without leaving the launcher in an ambiguous state.

## 3. Manual Windows 11 Graphical Acceptance Checklist

1. Run `.\dist\outpost-windows-x64\outpost-launcher.exe`.
2. Verify installation path and version display, then click **PLAY**.
3. Confirm `outpost-client.exe` window opens and renders the Main Menu.
4. Enter **Singleplayer**, load a world, return to menu, and close the game normally.
5. Confirm launcher detects normal exit (`Game exited (code Some(0))`).
6. Launch again; close the launcher while the game is running and verify the game remains independent (`close_launcher_on_exit = false`).
7. Relaunch the launcher and confirm profiles, settings, and diagnostic logs (`.\logs\`) persist cleanly.

## 4. Known Limitations

- Interactive Windows 11 graphical click-through is preserved for manual owner acceptance (CLI environment does not run interactive desktop GUI).
- Live Microsoft OAuth2 and live `26.4.1` server interoperability remain outside A.5.5 scope.
