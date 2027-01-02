# External API Requirements

OUTPOST separates core offline functionality from external online services. None of the keys below are hardcoded in the repository; they must be provided via environment variables or user/operator configuration.

## 1. Microsoft / Minecraft Services (Optional)
- **Purpose**: Official Microsoft account sign-in (OAuth 2.0 Authorization Code Flow + PKCE S256 + OIDC via default system browser) and Minecraft ownership/profile/skin retrieval.
- **Microsoft Entra App Registration Requirements**:
  - **Application platform**: `Mobile and desktop applications`
  - **System-browser redirect URI**: `http://localhost` (OUTPOST binds an ephemeral loopback port `http://localhost:<port>`)
  - **Public client flows**: Enabled (`Allow public client flows` = Yes; no client secret is required or embedded in the desktop executable)
  - **Environment variable**: Set `OUTPOST_MS_CLIENT_ID` to your Application (client) ID (legacy `OUTPOST_MS_CLIENT_ID` is also accepted).
  - Approval for Xbox Live / Minecraft Services API access.
- **Rules**:
  - Never collect Microsoft passwords directly.
  - Never embed client secrets in the desktop executable.
  - Never simulate ownership verification.
  - Clearly show configuration instructions until a valid `OUTPOST_MS_CLIENT_ID` is provided.

## 2. Native Outpost Services (`services/`)
- **Purpose**: Independent Outpost accounts, friends, presence, public server directory, and signed update manifests.
- **Endpoints (v1)**:
  - `POST /v1/auth/register`, `POST /v1/auth/login`, `POST /v1/auth/refresh`, `POST /v1/auth/logout`
  - `GET /v1/profile`, `PUT /v1/profile/skin`
  - `GET /v1/friends`, `POST /v1/friends/request`, `POST /v1/friends/block`
  - `GET /v1/servers`
  - `GET /v1/updates/{channel}/manifest.json` (Ed25519 signed)

## 3. Modrinth API v2 (Optional Content Provider)
- **Purpose**: Discovering Minecraft-compatible content (kept strictly separated from native Outpost mods).
- **Requirements**: Descriptive `User-Agent` header (`OutpostLauncher/<version> (<contact>)`). No API key required for public read endpoints.

## 4. CurseForge API v1 (Optional Content Provider)
- **Purpose**: Optional external content discovery.
- **Requirements**: Operator-supplied CurseForge API key (`OUTPOST_CURSEFORGE_API_KEY`) subject to CurseForge licensing and redistribution rules.

## 5. Discord Rich Presence (Optional)
- **Purpose**: Displaying current game/world/mode/duration in Discord.
- **Requirements**: Local Discord IPC socket and an Application ID (`OUTPOST_DISCORD_APP_ID`). Disabled cleanly if Discord is not running or the user disables Rich Presence. Never exposes private server IP addresses without explicit user consent.
