# Security & Privacy Assessment

## Threat Model & Mitigations

| Risk | Mitigation |
|---|---|
| Credential / token theft | Store OAuth & session tokens in OS secure keyring (Windows Credential Manager); store only non-secret metadata in `accounts.json`. Never log tokens or passwords. |
| Offline account impersonation | Username-only Offline Profiles are **disabled by default** via the opt-in Cargo feature `dev-offline-profiles` (enforced in both `outpost-launcher-core` APIs and launcher actions, never enabled in standard release builds). Standard offline play requires a previously verified cached Microsoft account. When `dev-offline-profiles` is explicitly enabled for development/testing, profiles use deterministic UUIDv3 (`MD5("OfflinePlayer:" + username)`) stored separately in `offline_profiles.json` with zero token fields and work only on servers explicitly configured with `online-mode=false`. |
| Path traversal in `.rcpack` / worlds / downloads | Every archive extraction and file operation validates normalized relative paths via `outpost_core::paths::safe_join`, rejecting `..`, absolute paths, drive letters, and reserved Windows names. Managed JRE ZIP extraction (`java_runtime.rs`) uses a single strict non-ZIP64 file-backed streaming extractor (Stored and Deflate only, optional data descriptors, IEEE CRC-32 verification, Central Directory/Local Header cross-checks, non-overlapping spans, case-insensitive duplicate & file/directory collision checks, Unix symlink/special-file and Windows reparse-point rejection, trailing dot/space/control-char rejection, `create_new` file creation, and bounded memory/size/ratio limits: 64 KiB buffer, 10,000 entries, 16 MiB CD, 512 MiB per entry, 1 GiB total, 200:1 ratio above 1 MiB). ZIP64, multi-disk, and encrypted archives are rejected. |
| Corrupt or tampered downloads | SHA-256 verification before atomic rename. Downloads stay in `downloads/tmp/` until verified. Release update manifests require Ed25519 signature verification before install. |
| Malicious mods | *Launcher scope:* The desktop launcher manages Minecraft: Java Edition installations and does not run an in-process WASI mod sandbox. Any third-party mods installed by the user execute inside the launched JVM with normal user permissions; only install mods from trusted sources. |
| Secret leakage in exports | Diagnostic log exports apply pattern-based redaction for OAuth tokens, query/code parameters, and secrets before writing reports. |
| Environment variable leakage | Game processes spawn with explicit per-instance env vars only; launcher secrets are never inherited blindly. |
| DoS / Replay on multiplayer server | Packet size limits, per-connection token-bucket rate limiting, and anti-replay nonce tracking inside `outpost-network`. |

## Privacy Principles

- **Zero unnecessary telemetry**: Disabled by default; crash-log sharing is strictly opt-in with user preview before upload.
- **Local-first**: Offline accounts, single-player worlds, instances, and settings work with zero internet connectivity.
- **Clear removal**: Logging out or removing an account clears both metadata and keyring credentials.

## Responsible Vulnerability Reporting

If you discover a security vulnerability in OUTPOST Launcher (authentication, token storage, download verification, archive extraction, path traversal, or launch argument handling):

1. **Do not** open a public issue containing exploit details, credentials, or user data.
2. If **GitHub Security Advisories** are enabled on the repository, submit a private report through the repository's **Security** tab. Otherwise, contact the maintainer privately through the repository profile before posting publicly.
3. Include a concise description, affected commit/version, reproduction steps, and potential impact.
4. Never include real access tokens, OAuth codes, passwords, or personal file paths in reports.
