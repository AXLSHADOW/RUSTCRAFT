use crate::microsoft_device::{AuthError, CredentialStore, SecretToken};

#[cfg(not(windows))]
use crate::microsoft_device::UnavailableOsKeyringStore;
#[cfg(windows)]
use crate::windows_credman::WindowsCredentialManager;

/// Magic header identifying OUTPOST credential blobs stored in OS credential managers.
pub const CREDENTIAL_BLOB_MAGIC: &[u8; 4] = b"RCCC";
/// Current version of the binary credential blob layout.
pub const CREDENTIAL_BLOB_VERSION: u8 = 1;
/// Matches Windows `CRED_MAX_CREDENTIAL_BLOB_SIZE` (`2560` bytes).
pub const MAX_CREDENTIAL_BLOB_BYTES: usize = 2560;
/// Maximum allowed length for a credential `account_key`.
pub const MAX_ACCOUNT_KEY_LEN: usize = 128;
/// Prefix isolating OUTPOST generic credentials from all other applications.
pub const CREDENTIAL_TARGET_PREFIX: &str = "OUTPOST/auth/v1/";

/// Best-effort safe zeroing of sensitive byte buffers without `unsafe`.
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = 0;
    }
    std::hint::black_box(&buf);
}

/// Validates `account_key` and formats a stable, non-secret OS credential target name.
/// Target names never contain access tokens or refresh tokens.
pub fn format_target_name(account_key: &str) -> Result<String, AuthError> {
    let trimmed = account_key.trim();
    if trimmed.is_empty() {
        return Err(AuthError::InvalidResponse(
            "account_key cannot be empty".into(),
        ));
    }
    if trimmed.len() > MAX_ACCOUNT_KEY_LEN {
        return Err(AuthError::InvalidResponse(format!(
            "account_key exceeds max length of {MAX_ACCOUNT_KEY_LEN}"
        )));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(AuthError::InvalidResponse(
            "account_key may only contain ASCII letters, digits, '-', '_', and '.'".into(),
        ));
    }
    Ok(format!("{CREDENTIAL_TARGET_PREFIX}{trimmed}"))
}

/// Encodes tokens into the versioned bounded binary format:
/// `[magic: 4B ("RCCC")][version: 1B][access_len: u16 BE][access][has_refresh: 1B][optional refresh_len + refresh]`.
pub fn encode_credential_blob(
    access: &SecretToken,
    refresh: Option<&SecretToken>,
) -> Result<Vec<u8>, AuthError> {
    let access_bytes = access.expose().as_bytes();
    if access_bytes.is_empty() {
        return Err(AuthError::InvalidResponse(
            "access token cannot be empty".into(),
        ));
    }
    let access_len = u16::try_from(access_bytes.len())
        .map_err(|_| AuthError::InvalidResponse("access token exceeds u16 length".into()))?;
    let refresh_bytes = refresh.map(|t| t.expose().as_bytes()).unwrap_or(&[]);
    let refresh_len = u16::try_from(refresh_bytes.len())
        .map_err(|_| AuthError::InvalidResponse("refresh token exceeds u16 length".into()))?;

    let total = 4
        + 1
        + 2
        + access_bytes.len()
        + 1
        + if refresh.is_some() {
            2 + refresh_bytes.len()
        } else {
            0
        };
    if total > MAX_CREDENTIAL_BLOB_BYTES {
        return Err(AuthError::InvalidResponse(format!(
            "credential blob size {total} exceeds max {MAX_CREDENTIAL_BLOB_BYTES} bytes"
        )));
    }

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(CREDENTIAL_BLOB_MAGIC);
    out.push(CREDENTIAL_BLOB_VERSION);
    out.extend_from_slice(&access_len.to_be_bytes());
    out.extend_from_slice(access_bytes);
    match refresh {
        Some(_) => {
            out.push(1);
            out.extend_from_slice(&refresh_len.to_be_bytes());
            out.extend_from_slice(refresh_bytes);
        }
        None => out.push(0),
    }
    Ok(out)
}

/// Decodes and strictly validates a versioned credential blob.
pub fn decode_credential_blob(
    bytes: &[u8],
) -> Result<(SecretToken, Option<SecretToken>), AuthError> {
    if bytes.len() > MAX_CREDENTIAL_BLOB_BYTES {
        return Err(AuthError::InvalidResponse(
            "stored credential blob exceeds maximum allowed size".into(),
        ));
    }
    if bytes.len() < 8 {
        return Err(AuthError::InvalidResponse(
            "stored credential blob is truncated".into(),
        ));
    }
    if &bytes[..4] != CREDENTIAL_BLOB_MAGIC {
        return Err(AuthError::InvalidResponse(
            "stored credential blob has invalid magic header".into(),
        ));
    }
    let version = bytes[4];
    if version != CREDENTIAL_BLOB_VERSION {
        return Err(AuthError::InvalidResponse(format!(
            "unsupported credential blob version {version}"
        )));
    }

    let mut cursor = 5usize;
    let access_len = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
    cursor += 2;
    if access_len == 0 || cursor.saturating_add(access_len) >= bytes.len() {
        return Err(AuthError::InvalidResponse(
            "stored credential blob access token length is invalid".into(),
        ));
    }
    let access_str = std::str::from_utf8(&bytes[cursor..cursor + access_len])
        .map_err(|_| AuthError::InvalidResponse("stored access token is not valid UTF-8".into()))?;
    cursor += access_len;

    let has_refresh = bytes[cursor];
    cursor += 1;
    let refresh = match has_refresh {
        0 => None,
        1 => {
            if cursor.saturating_add(2) > bytes.len() {
                return Err(AuthError::InvalidResponse(
                    "stored credential blob refresh length is truncated".into(),
                ));
            }
            let rlen = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
            cursor += 2;
            if cursor.saturating_add(rlen) > bytes.len() {
                return Err(AuthError::InvalidResponse(
                    "stored credential blob refresh token is truncated".into(),
                ));
            }
            let rstr = std::str::from_utf8(&bytes[cursor..cursor + rlen]).map_err(|_| {
                AuthError::InvalidResponse("stored refresh token is not valid UTF-8".into())
            })?;
            cursor += rlen;
            Some(SecretToken::new(rstr))
        }
        other => {
            return Err(AuthError::InvalidResponse(format!(
                "invalid refresh marker byte {other}"
            )));
        }
    };

    if cursor != bytes.len() {
        return Err(AuthError::InvalidResponse(
            "stored credential blob has unexpected trailing bytes".into(),
        ));
    }
    Ok((SecretToken::new(access_str), refresh))
}

/// Platform-isolated credential storage backend.
///
/// - **Windows:** Uses native Windows Credential Manager (`CredWriteW`/`CredReadW`/`CredDeleteW`/`CredFree`).
/// - **Non-Windows:** Fails closed with [`AuthError::KeyringUnavailable`] — **never falls back to plaintext files.**
#[derive(Debug, Default)]
pub struct PlatformCredentialStore {
    #[cfg(windows)]
    inner: WindowsCredentialManager,
    #[cfg(not(windows))]
    inner: UnavailableOsKeyringStore,
}

impl PlatformCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn backend_name(&self) -> &'static str {
        #[cfg(windows)]
        {
            "windows-credential-manager"
        }
        #[cfg(not(windows))]
        {
            "os-keyring (unlinked; fail-closed)"
        }
    }
}

impl CredentialStore for PlatformCredentialStore {
    fn store(
        &self,
        account_key: &str,
        access: &SecretToken,
        refresh: Option<&SecretToken>,
    ) -> Result<(), AuthError> {
        let _ = format_target_name(account_key)?;
        self.inner.store(account_key, access, refresh)
    }

    fn load(
        &self,
        account_key: &str,
    ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
        let _ = format_target_name(account_key)?;
        self.inner.load(account_key)
    }

    fn delete(&self, account_key: &str) -> Result<(), AuthError> {
        let _ = format_target_name(account_key)?;
        self.inner.delete(account_key)
    }
}

/// Explicit logout helper clearing credentials from any [`CredentialStore`].
pub fn logout_and_clear_credentials<S: CredentialStore>(
    store: &S,
    account_key: &str,
) -> Result<(), AuthError> {
    store.delete(account_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft_device::MemoryCredentialStore;

    #[test]
    fn target_name_validation_and_stability() {
        assert_eq!(
            format_target_name("player_1.main-profile").unwrap(),
            "OUTPOST/auth/v1/player_1.main-profile"
        );
        assert!(format_target_name("").is_err());
        assert!(format_target_name("bad/path").is_err());
        assert!(format_target_name(&"a".repeat(MAX_ACCOUNT_KEY_LEN + 1)).is_err());
    }

    #[test]
    fn credential_blob_roundtrip_and_strict_validation() {
        let access = SecretToken::new("access-token-abc");
        let refresh = SecretToken::new("refresh-token-xyz");
        let mut blob = encode_credential_blob(&access, Some(&refresh)).unwrap();
        let (a, r) = decode_credential_blob(&blob).unwrap();
        assert_eq!(a.expose(), "access-token-abc");
        assert_eq!(r.unwrap().expose(), "refresh-token-xyz");

        // Unsupported version rejected
        blob[4] = 99;
        assert!(decode_credential_blob(&blob).is_err());
        blob[4] = CREDENTIAL_BLOB_VERSION;

        // Invalid magic rejected
        blob[0] = b'X';
        assert!(decode_credential_blob(&blob).is_err());
        blob[0] = b'R';

        // Trailing byte rejected
        blob.push(0x00);
        assert!(decode_credential_blob(&blob).is_err());

        // Oversized rejected
        let huge = SecretToken::new("x".repeat(MAX_CREDENTIAL_BLOB_BYTES));
        assert!(encode_credential_blob(&huge, None).is_err());

        // Zeroize clears bytes
        zeroize_bytes(&mut blob);
        assert!(blob.iter().all(|&b| b == 0));
    }

    #[test]
    fn logout_deletes_credentials_from_store() {
        let store = MemoryCredentialStore::default();
        store
            .store("acc-1", &SecretToken::new("access"), None)
            .unwrap();
        assert!(store.load("acc-1").unwrap().is_some());
        logout_and_clear_credentials(&store, "acc-1").unwrap();
        assert!(store.load("acc-1").unwrap().is_none());
    }
}
