# OUTPOST Launcher — Offline-First Architecture

OUTPOST Launcher prioritizes reliable, offline-first management and inspection of legitimate Minecraft: Java Edition installations while keeping Microsoft authentication safely isolated and preserved for future reactivation.

## Provider Isolation

Microsoft authentication code is **preserved intact** in `crates/authentication`:

- `microsoft_oauth.rs` — OAuth 2.0 Authorization Code + PKCE (`S256`) + loopback callback listener
- `oidc.rs` — RS256 signature verification, JWKS caching, issuer/audience/temporal/nonce validation
- `microsoft_device.rs` — device-code types, `SecretToken`, `AuthError`, `AuthenticatedSession`, `CredentialStore`
- `xbox_services.rs` — Xbox Live, XSTS, Minecraft Services parsers and endpoints
- `auth_coordinator.rs` — full async lifecycle coordinator
- `windows_credman.rs` / `credential_storage.rs` — OS credential storage
- `reqwest_client.rs` / `http_client.rs` — rustls HTTPS transport

A new centralized abstraction in `crates/authentication/src/provider.rs` (`AuthProviderKind`, `AuthProviderStatus`, `AuthProviderConfig`) controls whether Microsoft authentication is active.

In the current offline-first phase:

- `OutpostLauncherConfig::microsoft_auth_enabled` defaults to `false`.
- `OutpostLauncherConfig::offline_mode_preferred` defaults to `true`.
- No Microsoft Client ID is required to open the launcher, browse cached metadata, inspect local installations, or detect Java runtimes.
- No automatic Microsoft authentication or Minecraft Services HTTP calls occur when the provider is disabled.
- The existing Microsoft auth implementation is not deleted and can be re-enabled by setting `microsoft_auth_enabled: true` in `outpost_config.json` (or `OUTPOST_ENABLE_MICROSOFT_AUTH=1` in debug builds).

## Offline-First Functionality

Available without an internet connection:

- Launcher startup with cached Mojang version manifest (`<mc_root>/versions/version_manifest_v2.json`).
- Discovery of locally installed Minecraft versions under `<mc_root>/versions/`.
- Local reading of version metadata JSON (`required_java_major()`).
- Detection of installed Java runtimes (vendor, version, architecture) and compatibility checking.
- Local installation inspection (`inspect_local_installation`) reporting missing version JSON, client JAR, classpath libraries, asset index, and missing asset objects.
- Safe version deletion (`delete_version_files_safely`) removing only `versions/<version_id>/` and preserving shared `libraries/`, `assets/`, `saves/`, `mods/`, `resourcepacks/`, `shaderpacks/`, and config files.
- Settings, themes, logs, diagnostics, and crash context inspection.

Requires an internet connection:

- Refreshing the Mojang version manifest.
- Downloading new Minecraft versions, missing libraries, or missing assets.
- Downloading Eclipse Temurin managed Java runtimes from Adoptium.
- Microsoft sign-in, token refresh, and online ownership/entitlement verification.
- Online-mode multiplayer authentication.

## Offline Profiles (Offline-Mode Servers & Single-Player)

Users without a Microsoft account can create local username-based **Offline Profiles** (`crates/launcher-core/src/offline_profiles.rs`):

- Stored separately in `%APPDATA%\.outpost\config\offline_profiles.json` (no OAuth, Xbox, or Minecraft Services tokens).
- Enforces Minecraft Java username rules (`3–16` ASCII chars: letters, digits, `_`).
- Computes deterministic Minecraft-compatible UUIDv3 via `MD5("OfflinePlayer:<username>")`.
- Launches installed versions using `user_type: "legacy"`, `access_token: "0"`, and `client_id: "0"`.
- Works only on single-player, LAN, and multiplayer servers explicitly configured to accept offline-mode clients (e.g., Aternos servers with offline mode enabled). Does **not** bypass online-mode authentication.

## Offline Launch Eligibility & Licensing

`evaluate_offline_launch_eligibility` in `crates/launcher-core/src/accounts.rs` enforces:

- **Eligible only** when a prior legitimate authenticated session cached a valid username, non-nil UUID, and verified `owns_java_edition == true`.
- **Never** fabricates a UUID, username, or fake Microsoft access token.
- **Never** bypasses Minecraft ownership/entitlement verification.
- When Microsoft authentication is disabled, launching does not silently hit Microsoft Services or fake an online session; it verifies local installation integrity and cached eligibility and explains the current phase limitation.

## Multiplayer Compatibility

`MultiplayerCompatibility::for_mode` explicitly distinguishes:

- **Single-Player Offline**: Allowed for eligible cached sessions.
- **LAN Multiplayer**: Separate from online-mode Mojang authentication.
- **Online-Mode Multiplayer Servers**: Require a valid authenticated Microsoft account and active session.
- **Offline-Mode Servers**: Depend on server configuration; OUTPOST does not promise universal server compatibility and never impersonates players or bypasses online-mode authentication.
