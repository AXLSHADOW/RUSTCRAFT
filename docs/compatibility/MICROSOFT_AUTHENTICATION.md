# OUTPOST — Microsoft & Minecraft Java Authentication (Remediation A.3)

**Branch:** `remediation-a3-microsoft-authentication`
**Base:** `70587777ffb1420d1fdf77f17a289a1108daa2dd` (`remediation-a4-credential-manager-stable`)
**Live Microsoft Test Status:** **UNVERIFIED / OPT-IN** (requires `OUTPOST_MS_CLIENT_ID`, rustls HTTPS client crate, and authorized account)

## 1. Modules Added

- `crates/authentication/src/http_client.rs`
  - `AsyncHttpClient` trait, redacted `HttpRequest` / `HttpResponse`, `validate_https_endpoint`, `reject_redirect_status` (`301`/`302`/`303`/`307`/`308` rejected to prevent bearer-token leakage).
  - `LoopbackHttpClient` (bounded streaming HTTP/1.1 client over `tokio::net::TcpStream` with timeouts and cooperative cancellation for deterministic mock HTTP testing).
- `crates/authentication/src/reqwest_client.rs` (added in **Remediation A.3.1**)
  - `ReqwestHttpClient` using `reqwest 0.12.28` with `rustls-tls` + `http2` (zero OpenSSL), HTTPS-only, disabled redirects, WebPKI roots, streaming `128 KiB` cap, connect/request timeouts, and cooperative cancellation. See [PRODUCTION_HTTPS_TRANSPORT.md](PRODUCTION_HTTPS_TRANSPORT.md).
- `crates/authentication/src/auth_coordinator.rs`
  - `AuthCoordinator<H, S>` orchestrating:
    1. `begin_device_auth` → `POST /devicecode` (requires non-empty `client_id`; never hardcoded)
    2. `poll_device_auth` → `POST /token` (handles `authorization_pending`, `slow_down` +5s backoff, `expired_token`, `authorization_declined`, cancellation)
    3. `complete_minecraft_login` → Xbox Live → XSTS (verifies `uhs` match) → Minecraft Services → Entitlement (`product_minecraft`/`game_minecraft`) → Profile (UUID + username validation) → A.4 `CredentialStore::store`
    4. `refresh_session` → single-flight `tokio::sync::Mutex<()>` + monotonic `refresh_generation` preventing stale overwrites
    5. `join_server` → `POST sessionserver.mojang.com/session/minecraft/join`
    6. `logout` → `logout_and_clear_credentials`

## 2. Security Properties

- Zero new external crates downloaded; zero `unsafe` added.
- Secrets redacted in `Debug` for `SecretToken`, `XboxToken`, `HttpRequest`, and `HttpResponse`.
- Redirects rejected before following; response bodies capped at `128 KiB`.
- Credentials saved **only** after entitlement and profile verification succeed.
- **No protocol `779` crypto invented:** `26.4.1` `clientKey`/`signature` key agreement and `ApplyOptions` bitflags remain blocked in A.2.2 pending Java 25 `javap`.
