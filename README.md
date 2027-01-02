<div align="center">

<img src="assets/outpost/outpost_logo.png" alt="OUTPOST Launcher Logo" width="128" height="128" />

# OUTPOST Launcher

**A fast, native, offline-first Minecraft: Java Edition desktop launcher built in pure Rust + Bevy.**

*Zero console windows · Adaptive potato-to-server performance · Verified downloads · Security-first architecture*

![Version](https://img.shields.io/badge/version-0.1.0-4caf82?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078d4?style=flat-square)
![Rust](https://img.shields.io/badge/Rust-2021%20Edition-f74c00?style=flat-square)
![Bevy](https://img.shields.io/badge/Bevy-0.20.1-232326?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-blue?style=flat-square)

</div>

---

> **Disclaimer:** NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT. OUTPOST Launcher is an independent third-party launcher that never fabricates Microsoft credentials or bypasses online-mode Minecraft ownership or licensing checks.

---

## Why OUTPOST Launcher?

Most modern game launchers wrap a heavy browser engine (Electron / Chromium) that eats hundreds of megabytes of RAM before you even click **Play**. **OUTPOST Launcher** is engineered differently from the ground up:

- **100% Native Windows GUI** — Compiled straight to native x64 machine code with `#![windows_subsystem = "windows"]` and `CREATE_NO_WINDOW` on helper calls. Double-click to open directly with **zero background terminal or console flash**.
- **Potato PC to Server-Class Adaptive Scaling** — Automatically detects your CPU core count and adapts graphics, memory, and thread usage on the fly so it runs smoothly on old integrated Intel HD laptops **and** flies on high-end workstations.
- **Instant, Non-Blocking Startup** — Opens the window immediately without blocking on Java runtime scans or large PNG decoding.
- **Offline-First Design** — Discovers local `.minecraft` installations, cached version catalogues, and installed Java runtimes with no internet required.
- **Safe Java Runtime Management** — Detects system runtimes and supports SHA-256 verified **Eclipse Temurin** LTS downloads (Adoptium API v3) with staged atomic replacement and rollback safety.
- **Security-First Authentication** — Isolated Microsoft OAuth 2.0 + PKCE (`S256`), OIDC `RS256`/JWKS verification, and Windows Credential Manager storage (disabled by default in offline-first mode).

---

## Performance & Optimization Highlights

Every release binary is built with `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, and `panic = "abort"`:

| Optimization | Before | After | Impact |
|---|---:|---:|---|
| **Release Executable Size** | `91.38 MB` | **`67.21 MB`** | **-26.4% smaller** (faster cold load) |
| **Single-File `Setup.exe`** | — | **`22.18 MB`** | LZMA2/ultra64 self-contained installer |
| **Windows PE Subsystem** | Console (`WINDOWS_CUI`) | **`WINDOWS_GUI`** | Zero background terminal window |
| **Main-Thread Startup PNG Decode** | 7 PNGs (`~8.17 MB`) | **2 tiny icons (`~95 KB`)** | **-98.8% blocking startup decode** |
| **Java Runtime Detection** | Blocking before window | **Async background scan** | Instant frame-1 paint |
| **2D UI Anti-Aliasing** | Default MSAA | **`Msaa::Off`** | Lower VRAM & faster GPU fill-rate |
| **GPU Power Preference** | HighPerformance | **`LowPower` + `WebGPU`** | Broad integrated/old GPU compatibility |

### Adaptive Hardware Scaling

| Capability | Potato / Low-Spec PC (`<= 4` threads) | Mid-Range / Server PC (`> 4` threads) |
|---|---|---|
| **Background Decoding** | Single-thread sequential, downscaled `640×360` (~4.4× less VRAM) | Parallel multi-thread, full native resolution (`1280×720` / `1344×756`) |
| **Animations** | Auto-enables `reduced_motion` | Full smooth UI transitions |
| **Idle CPU Polling** | `750 ms` focused / `2000 ms` unfocused | `500 ms` focused / `1000 ms` unfocused (`Continuous` during active work) |
| **Tokio Async Workers** | `1` thread on dual-core (`<= 2` threads) | `2` threads |

---

## Architecture

```mermaid
flowchart TD
    UI["outpost-launcher.exe\n(Native Bevy 0.20.1 Desktop UI)"]
    CORE["crates/launcher-core\n(Manifests, SHA-1 Downloads, Java Manager, JVM Builder)"]
    AUTH["crates/authentication\n(Isolated OAuth 2.0 + PKCE, OIDC RS256, CredMan)"]
    SUPPORT["crates/shared · core · downloads · instances"]
    OPT["crates/content · modding · updater\n(Optional Manifest Schemas)"]
    MC["Local .minecraft & Managed Java Runtimes"]

    UI --> CORE
    UI --> AUTH
    UI --> SUPPORT
    CORE --> SUPPORT
    CORE --> MC
    AUTH -.->|"Disabled by default\n(offline-first mode)"| MC
    OPT -.->|"Future integrations"| CORE
```

### Workspace Layout

| Component | Path | Responsibility |
|---|---|---|
| **Desktop UI** | `launcher/src-tauri/` | Native Bevy `0.20.1` UI: Play, Accounts, Installations, Settings, Logs & Diagnostics, About, Changelog, and 5 built-in themes (`OUTPOST Dark`, `Midnight`, `Forest`, `Obsidian`, `Minimal`) |
| **Launcher Core** | `crates/launcher-core/` | Mojang `version_manifest_v2.json` & `<id>.json` codecs, SHA-1 verified atomic downloads, offline discovery, safe Eclipse Temurin Java installer, JVM launch builder, config persistence |
| **Authentication** | `crates/authentication/` | Isolated `AuthProviderConfig`, Microsoft OAuth 2.0 + PKCE (`S256`), OIDC `RS256`/JWKS verification, Xbox Live / XSTS / Minecraft Services, Windows Credential Manager |
| **Shared & Core** | `crates/{shared,core,downloads,instances}/` | Shared DTOs, error types, download queue, and instance models |
| **Optional Modules** | `crates/{content,modding,updater}/` | Lightweight manifest schemas reserved for future content, modpack, and updater integrations |

> **Scope note:** OUTPOST is strictly a **Minecraft: Java Edition launcher**. It launches Minecraft through your own installed Java runtime and game files and does not reimplement Minecraft gameplay, rendering, world generation, or a dedicated game server.

---

## Single-File Windows Installer

The Windows release ships as a single self-contained **`OUTPOST-Launcher-Setup-0.1.0-x64.exe`** (`22.18 MB`) with:
- Automatic **Dark / Light theme** matching your Windows settings
- Dedicated **Welcome** & mandatory **Terms and Conditions** acceptance screen
- **Install directory picker** (with bare drive-root protection)
- **Full installation** by default (native app, branding icons, diagnostics helper, and built-in uninstaller)
- Optional **Desktop shortcut**, **Start Menu shortcut**, **Launch with Windows**, and **User `PATH`** integration
- Clean **Add/Remove Programs** uninstaller that preserves `%APPDATA%\.minecraft` and asks before removing `%APPDATA%\.outpost`

---

## Tech Stack

- **Language:** Rust (2021 Edition)
- **UI & Rendering:** Bevy `0.20.1` (`wgpu`, `winit`, `Msaa::Off`, reactive low-power mode)
- **Async Runtime:** Tokio (`rt-multi-thread`, adaptive worker count)
- **Networking & TLS:** `reqwest` + `rustls` (no OpenSSL dependency)
- **Crypto & Integrity:** `sha2`, `sha1`, `rsa`, `constant_time_eq`, PKCE (`S256`), OIDC `RS256`/JWKS
- **Secret Storage:** Windows Credential Manager (`CredWriteW` / `CredReadW` / `CredDeleteW`)
- **Java Runtime Source:** Eclipse Temurin LTS via Adoptium API v3 (SHA-256 verified)
- **Serialization & Logging:** `serde`, `serde_json`, `tracing`, `tracing-subscriber`

---

## Building from Source

### Prerequisites
- **Rust** (`rustup` stable toolchain with `cargo` and `rustc`)
- **Windows MSVC** (`x86_64-pc-windows-msvc` with Visual Studio C++ Build Tools + Windows SDK)

> **Build directory:** `.cargo/config.toml` sets `target-dir = "../OUTPOST-BUILD"` to keep the repository itself clean and compact. Override anytime with the `CARGO_TARGET_DIR` environment variable.

### Commands

```powershell
# Check entire workspace
cargo check --workspace

# Run launcher-core tests
cargo test -p outpost-launcher-core

# Build optimized native Windows GUI release binary
cargo build --release -p outpost-launcher --bin outpost-launcher --no-default-features

# Run startup diagnostics check
..\OUTPOST-BUILD\release\outpost-launcher.exe --check

# Package Windows x64 standalone distribution (requires valid OUTPOST_MS_CLIENT_ID)
.\scripts\package_windows.ps1
```

---

## Privacy, Security & Compliance

- **No private data or credentials in the repository:** Zero hardcoded tokens, secrets, API keys, or user paths.
- **No game files distributed:** Zero copyrighted Minecraft binaries (`client.jar` / `server.jar`), textures, audio, or proprietary Mojang/Microsoft code.
- **Local storage:** Launcher config & logs live in `%APPDATA%\.outpost`; Minecraft files live in `%APPDATA%\.minecraft` (or your chosen directory).
- **Trademarks:** *Minecraft* is a trademark of Mojang Synergies AB. *Microsoft*, *Xbox*, and *Windows* are trademarks of the Microsoft group of companies.
- **Authentication:** Online-mode multiplayer requires a legitimately authenticated Microsoft account with Minecraft: Java Edition ownership. Development-only Offline Profiles are strictly gated behind the opt-in `dev-offline-profiles` Cargo feature (never enabled in release builds).
- **License:** Original OUTPOST Launcher source code is released under the [MIT License](LICENSE).

---

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Offline-First Architecture](docs/OFFLINE_FIRST_ARCHITECTURE.md)
- [Security & Privacy](docs/SECURITY.md)
- [External APIs](docs/EXTERNAL_APIS.md)
- [Asset Provenance](docs/ASSET_PROVENANCE.md)
- [Milestones](docs/MILESTONES.md)
- [Changelog](CHANGELOG.md)
