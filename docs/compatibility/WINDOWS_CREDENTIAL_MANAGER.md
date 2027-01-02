# OUTPOST — Native Windows Credential Manager Integration (Remediation A.4)

**Branch:** `remediation-a4-windows-credential-manager`
**Base:** `a0fecfc5ea2c693f6442c3501831790cb312a1a4` (`remediation-a2-authentication-stable`)

## 1. Architecture & APIs

- **Windows (`#[cfg(windows)]`):** `crates/authentication/src/windows_credman.rs` wraps `CredWriteW`, `CredReadW`, `CredDeleteW`, and `CredFree` via `windows-sys = "0.61"` (`Win32_Foundation`, `Win32_Security_Credentials`, already present in `Cargo.lock`).
- **Non-Windows (`#[cfg(not(windows))]`):** `PlatformCredentialStore` retains fail-closed `UnavailableOsKeyringStore` behavior — zero plaintext disk fallback.
- All `unsafe` Win32 FFI calls are isolated in `windows_credman.rs` with explicit `SAFETY:` invariants and an RAII `CredPtr` drop guard calling `CredFree`.

## 2. Target Naming & Binary Blob Format

- **Target name:** `OUTPOST/auth/v1/<account_key>` (UTF-16 NUL-terminated for Win32).
  - `account_key` must be `1..=128` ASCII `[A-Za-z0-9._-]`. Never contains access or refresh tokens.
  - Multiple accounts remain strictly isolated; deleting one target never affects another.
- **Persistence:** `CRED_TYPE_GENERIC` with `CRED_PERSIST_LOCAL_MACHINE`.
- **Versioned blob format (max `2560` bytes / `CRED_MAX_CREDENTIAL_BLOB_SIZE`):**
  `[magic: 4B "RCCC"][version: 1B (1)][access_len: u16 BE][access_utf8][has_refresh: 1B][optional refresh_len: u16 BE + refresh_utf8]`
- Rejects bad magic, unsupported version, truncated payloads, invalid UTF-8, trailing bytes, and oversized blobs.

## 3. Error Handling & Security Properties

- `ERROR_NOT_FOUND`: `load` returns `Ok(None)`; `delete` returns `Ok(())` (idempotent logout).
- `ERROR_ACCESS_DENIED`: returns `Err(AuthError::AccessDenied(_))`.
- Other Win32 errors: returns `Err(AuthError::KeyringUnavailable("... Win32 error <code>"))` without leaking secrets.
- Encoded/copied blob buffers are cleared with `zeroize_bytes` immediately after `CredWriteW` and `decode_credential_blob`.
- **Security limitation:** Windows Credential Manager protects secrets at the OS user-profile level (DPAPI), **not** hardware-backed enclave protection.
- **Scope limitation:** Credential storage alone does not enable live Microsoft OAuth or protocol `779` online-mode gameplay.
