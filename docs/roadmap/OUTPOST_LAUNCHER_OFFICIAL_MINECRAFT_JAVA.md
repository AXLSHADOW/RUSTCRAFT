# OUTPOST Launcher — Official Minecraft: Java Edition

**Branch:** `stage-outpost-launcher-minecraft-java`  
**Baseline Commit:** `0ed3ca74c90dbd37df1b3e40771b46892430ccf7` (`phase-6-4-gameplay-ui-multiplayer-interaction-stable`)  
**Scope:** Standalone OUTPOST Launcher repository

> **Disclaimer:** OUTPOST Launcher is an independent third-party launcher for official Minecraft: Java Edition and is not affiliated with Mojang Studios or Microsoft Corporation.

---

## 1. Branding & Asset Pipeline

- **Product Name:** `OUTPOST Launcher` (`outpost-launcher.exe`, `outpost.rc` Windows `VERSIONINFO` + embedded `IDI_ICON1`).
- **Source Artwork:** User-supplied OUTPOST artwork saved at `assets/outpost/source_artwork.jpg`.
- **Generated Assets:**
  - `assets/outpost/outpost_splash.png` (`1024x1024`)
  - `assets/outpost/outpost_logo.png` (`512x512`, embedded via `include_bytes!` in the Bevy UI)
  - `assets/outpost/outpost_icon_256.png` (tower-focused rounded-square crop with teal border for crisp small-size legibility)
  - `assets/outpost/icons/icon_{16,24,32,48,64,128,256}.png`
  - `assets/outpost/outpost.ico` (multi-resolution Windows ICO containing 16–256px)

---

## 2. Official Minecraft: Java Edition Launch Pipeline

1. **Version Manifest & Metadata (`crates/launcher-core/src/minecraft.rs`):**
   - Parses `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` and per-version `<id>.json` metadata.
   - Evaluates Mojang `rules` (`os.name`, `os.arch`, `features`) for both modern `arguments.{jvm,game}` and legacy `minecraftArguments`.
   - Enforces official host allowlist (`ALLOWED_DOWNLOAD_HOSTS`) and path-traversal rejection (`validate_safe_relative_path`).
2. **Verified Installer (`crates/launcher-core/src/mojang_download.rs`):**
   - Downloads and verifies client JAR, libraries, native DLLs, asset index, and asset objects using SHA-1 verification and atomic `.part` -> rename writes.
   - Extracts native `.dll`/`.so`/`.dylib` files safely into `versions/<id>/natives/`.
3. **Java Runtime Detection (`crates/launcher-core/src/java_runtime.rs`):**
   - Probes `JAVA_HOME`, `PATH`, and standard Windows JDK directories; parses major version (`1.8` -> `8`, `17`, `21`, `25`); rejects incompatible Java versions (`found < required_major`).
4. **JVM Launch Command Builder & Process Tracking (`crates/launcher-core/src/launch_cmd.rs`, `process.rs`):**
   - Constructs `-Xms`, `-Xmx`, validated user JVM args, `-Djava.library.path`, `-cp`, `mainClass`, and substituted game arguments.
   - Redacts `auth_access_token` and `auth_xuid` in `redacted_args` before any logging or diagnostics.
   - Spawns official `java.exe`/`javaw.exe` via `launch_official_minecraft` (never launches `outpost-client.exe`).

---

## 3. Microsoft Authentication, Accounts & Config Migration

- **Authentication (`crates/launcher-core/src/accounts.rs`):** Uses `outpost-authentication` (`AuthCoordinator`) for Microsoft OAuth2 device-code -> Xbox Live -> XSTS -> Minecraft Services -> `entitlements/mcstore` -> `minecraft/profile` and Windows Credential Manager (`PlatformCredentialStore`). Requires `OUTPOST_MS_CLIENT_ID` (or legacy fallback `OUTPOST_MS_CLIENT_ID`).
- **Config Migration (`crates/launcher-core/src/config.rs`):** `OutpostLauncherConfig::load_or_migrate` migrates legacy `launcher_config.json` into `outpost_config.json` without losing window mode, resolution, or diagnostic settings.

### Microsoft OAuth Setup (Azure App Registration)

OUTPOST Launcher never hardcodes a client ID, never asks for passwords or client secrets, and uses the OAuth 2.0 **device-code flow** for public client applications:

1. Open the Azure Portal (**Microsoft Entra ID** → **App registrations** → **New registration**).
2. Register a **Public client** application (e.g., `OUTPOST Launcher`).
3. Under **Supported account types**, select **Personal Microsoft accounts only** (or **Accounts in any organizational directory and personal Microsoft accounts**).
4. Under **Authentication** → **Advanced settings**, enable **Allow public client flows** = **Yes** (required for device-code authentication without a client secret).
5. Ensure the application is permitted for Microsoft / Xbox Live / Minecraft sign-in (and no client secret is configured or required).
6. Copy the **Application (client) ID** and set the `OUTPOST_MS_CLIENT_ID` environment variable before launching OUTPOST Launcher:
   ```powershell
   $env:OUTPOST_MS_CLIENT_ID = "<your-application-client-id>"
   .\outpost-launcher.exe
   ```
7. In the launcher **Accounts** tab, click **Sign in with Microsoft**, open the displayed verification URL in your browser, and enter the one-time device code.

---

## 4. Testing, Known Limitations & Acceptance Status

- **Automated Tests:** Unit & mock tests for branding/migration, Mojang manifest/metadata parsing, rule evaluation, SHA-1 verification, Java version parsing/compatibility, JVM command construction, secret redaction, path traversal, and argument injection rejection.
- **Real-World Acceptance Status (Blocked in CLI Environment):**
  - `OUTPOST_MS_CLIENT_ID` / `OUTPOST_MS_CLIENT_ID` and a live authorized Microsoft account are not present in this headless CLI environment, so live Microsoft sign-in and live official Minecraft: Java Edition launch/gameplay (Section 12 steps 1–14) were **not** executed and are explicitly reported as pending manual interactive verification on Windows.
