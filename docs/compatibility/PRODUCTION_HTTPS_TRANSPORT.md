# OUTPOST — Production `rustls` HTTPS Transport (Remediation A.3.1)

**Branch:** `remediation-a3-1-production-https`
**Base:** `dc8771ba119651847c91b47ada4cacd2c938ce9a` (`remediation-a3-microsoft-authentication-stable`)
**Live Microsoft Test Status:** **NOT TESTED** (requires `OUTPOST_MS_CLIENT_ID` & authorized account)

## 1. Architecture & Dependency

- **Crate added:** `reqwest = { version = "0.12.28", default-features = false, features = ["rustls-tls", "http2"] }` in `crates/authentication/Cargo.toml` (**zero OpenSSL / `native-tls` dependency**).
- **Implementation:** `crates/authentication/src/reqwest_client.rs` (`ReqwestHttpClient` implementing `AsyncHttpClient`).
- **Production constructor:** `AuthCoordinator::with_production_https(client_id)` wires `ReqwestHttpClient` + `AuthEndpoints::default()` + `PlatformCredentialStore::new()`.
- **Note:** `client/src/main.rs` does not yet construct or invoke `AuthCoordinator` (UI connection coordinator belongs to A.5).

## 2. Security Configuration

- **TLS:** `use_rustls_tls()` with standard WebPKI root validation and hostname verification. No `danger_accept_invalid_certs` or custom permissive verifier.
- **HTTPS-only:** `.https_only(true)` plus explicit `validate_https_endpoint(&req.url)` — rejects plaintext `http://`.
- **Redirects disabled:** `.redirect(Policy::none())` plus explicit `reject_redirect_status` (`301`/`302`/`303`/`307`/`308` rejected before following so bearer tokens never leak across origins).
- **Streaming size limit:** `MAX_AUTH_RESPONSE_BYTES = 128 KiB` checked against both `Content-Length` and cumulative streamed chunks *before* buffering. Temporary buffers zeroized on oversize/UTF-8 errors.
- **Timeouts & cancellation:** Connect timeout (`10s`), request timeout (`15s`), and cooperative `tokio::sync::watch` cancellation via `tokio::select!`.
- **Secret redaction:** `classify_reqwest_error` calls `err.without_url()`; `Debug` omits client internals and tokens.

## 3. Verification Status Matrix

| Category | Status |
|---|---|
| `LoopbackHttpClient` mock HTTP e2e | **Mock HTTP tested** (A.3) |
| `ReqwestHttpClient` construction, HTTPS-only, method check, cancellation, redaction | **Unit tested** (A.3.1) |
| Local TLS test-CA mock HTTPS integration tests (`rcgen` + `tokio-rustls`, dev-only) | **Mock HTTPS tested** (A.3.1.1): trusted CA, untrusted CA, hostname mismatch, expired cert, TLS handshake failure, cross-origin `307` redirect rejection, oversized chunked streaming rejection, streaming timeout, streaming cancellation |
| In-place zeroization on UTF-8 error path (`err.into_bytes()`) | **Fixed** (A.3.1.1) |
| Live Microsoft OAuth/Xbox/XSTS/MC Services | **Not tested** (requires `OUTPOST_MS_CLIENT_ID` + authorized account) |
| Protocol `779` online-mode Minecraft server login | **Blocked** (A.2.2, Java 25 `javap` unavailable) |
