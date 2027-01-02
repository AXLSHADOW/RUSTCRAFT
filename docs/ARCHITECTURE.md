# OUTPOST Launcher — Architecture

## 1. Guiding Principles

1. **Launcher-only native Rust desktop application**: OUTPOST Launcher (`launcher/src-tauri`, binary `outpost-launcher`) is built with **native Rust + Bevy 0.20.1**. It launches Minecraft: Java Edition through the user's installed Java runtime and game files. It does **not** implement voxel gameplay, world generation, rendering, physics, entities, or a dedicated game server.
2. **Explicit dual-mode identity separation**: All launches route through `LaunchIdentity` (`crates/launcher-core/src/launch_cmd.rs`), separating `MicrosoftAccount`, `VerifiedCachedOffline`, and feature-gated `DevOfflineProfile`. Online mode never silently falls back to Offline mode.
3. **Production-safe feature gating**: Username-only Offline Profiles are disabled by default behind the opt-in Cargo feature `dev-offline-profiles` (`default = []`). `launcher/src-tauri/build.rs` rejects release builds with `dev-offline-profiles` enabled, and `scripts/package_windows.ps1` builds with `--no-default-features`.
4. **Crash-safe & atomic I/O**: Persistent writes (configs, manifests, game downloads, managed Java runtimes) use temp-file + atomic rename, path-traversal validation, HTTPS-only redirects, and SHA-1/SHA-256 verification.
5. **Independent original identity**: All branding assets under `assets/outpost/` are original procedural vector artwork documented in [ASSET_PROVENANCE.md](ASSET_PROVENANCE.md).

## 2. Current Workspace Layout (10 Crates)

```text
OUTPOST-LAUNCHER/
├── .cargo/config.toml              # External build dir: target-dir = "../OUTPOST-BUILD"
├── Cargo.toml                      # 10-crate workspace manifest & dev/release profiles
├── LICENSE                         # MIT License
├── README.md                       # Project overview, legal disclaimer & quick commands
├── CHANGELOG.md                    # Historical & current release notes
├── assets/outpost/                 # Original procedural OUTPOST branding (12 files)
├── docs/                           # Architecture, security, provenance & offline-first docs
├── scripts/
│   ├── package_windows.ps1         # Release Windows x64 packager (--no-default-features)
│   └── maintenance/
│       └── cleanup_build_artifacts.ps1
├── launcher/src-tauri/             # outpost-launcher (native Bevy 0.20.1 desktop UI)
│   ├── build.rs                    # Release-mode safeguard against dev-offline-profiles
│   ├── outpost.rc                  # Windows icon resource definition
│   └── src/
│       ├── main.rs                 # App init, window chrome, actions, scrolling & dialogs
│       ├── state.rs                # OutpostLauncherState, async orchestration & LaunchIdentity
│       ├── components.rs           # Reusable Bevy UI primitives & in-place progress nodes
│       ├── theme.rs                # Palette, typography & layout metrics
│       └── screens/                # Play, Accounts, Installations, Settings, Logs, About
└── crates/
    ├── launcher-core/              # Mojang downloads, Java manager, launch_cmd, accounts,
    │                               # offline_profiles (feature-gated), config, process, diagnostics
    ├── authentication/             # Microsoft OAuth 2.0 + PKCE, OIDC RS256/JWKS, Xbox/XSTS,
    │                               # Minecraft Services & Windows Credential Manager
    ├── core/                       # Shared paths, hardware detection & tracing setup
    ├── downloads/                  # Download queue types
    ├── instances/                  # Instance configuration model
    ├── shared/                     # Shared DTOs, error types & OUTPOST_VERSION
    ├── content/                    # Optional manifest schema (unused by default binary)
    ├── modding/                    # Optional manifest schema (unused by default binary)
    └── updater/                    # Optional signed update manifest schema (unused by default binary)
```

## 3. High-Level Dependency Flow

```mermaid
flowchart LR
    UI["outpost-launcher (Bevy 0.20.1)"] --> LC["outpost-launcher-core"]
    UI --> AUTH["outpost-authentication"]
    UI --> SHARED["outpost-shared"]
    LC --> AUTH
    LC --> CORE["outpost-core"]
    LC --> DL["outpost-downloads"]
    LC --> INST["outpost-instances"]
    LC --> SHARED
    AUTH --> SHARED
    CORE --> SHARED
    DL --> SHARED
    INST --> SHARED
```

## 4. Launch Pipeline & Identity Adapters

1. **Discovery & validation**: `mojang_download.rs` loads cached or fetched `version_manifest_v2.json` and inspects local `<mc_root>/versions/<id>/` installations. Downloads enforce HTTPS-only redirects (max 5 hops), trusted Mojang hosts, and SHA-1 checks.
2. **Java runtime selection**: `java_runtime.rs` detects system/managed runtimes, checks Minecraft major-version compatibility, and manages Adoptium API v3 LTS downloads with streamed SHA-256 verification, strict non-ZIP64 file-backed streaming ZIP extraction (CRC-32, exact sizes, path/collision/symlink/reparse/overlap checks, bounded 64 KiB buffer, 10,000 entries / 16 MiB CD / 512 MiB per entry / 1 GiB total / 200:1 ratio above 1 MiB), staged replacement with rollback, and interrupted backup recovery.
3. **Identity resolution**: `LaunchIdentity::into_args()` (`launch_cmd.rs`) strictly separates:
   - `MicrosoftAccount` — live Minecraft Services access token (`user_type = "msa"`).
   - `VerifiedCachedOffline` — previously verified owner offline (`access_token = "0"`, `user_type = "msa"`).
   - `DevOfflineProfile` — compiled only with `--features dev-offline-profiles` (`access_token = "0"`, `user_type = "legacy"`, deterministic UUIDv3).
4. **Command & process lifecycle**: `build_minecraft_jvm_command()` validates Java compatibility, RAM bounds, and user JVM args, substitutes placeholders, and outputs both live and redacted args. `process.rs` manages spawning, active-PID tracking, exit codes, and crash context collection.
5. **Diagnostics**: `diagnostics.rs` persists bounded logs and redacts OAuth tokens, CLI `--accessToken` / `--clientId` flags, secrets, and auth headers while keeping exit codes visible.

## 5. Runtime Storage Layout

```text
%APPDATA%\.outpost\
├── config\
│   ├── outpost_config.json         # Launcher settings, installations, launch mode
│   ├── accounts.json               # Non-secret Microsoft account metadata (tokens in CredMan)
│   └── offline_profiles.json       # Used only in dev-offline-profiles builds (zero tokens)
├── runtimes\
│   └── temurin-<major>\            # Managed Eclipse Temurin JRE installations
└── logs\                           # Rotated, secret-redacted launcher logs
```

Note: The directory `launcher/src-tauri/` retains its historical name for path stability across build scripts and tooling; it contains the native Rust + Bevy desktop application, not a Tauri web frontend.
