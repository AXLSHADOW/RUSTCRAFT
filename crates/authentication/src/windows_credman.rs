//! Native Windows Credential Manager backend (`CredWriteW` / `CredReadW` / `CredDeleteW` / `CredFree`).
//!
//! All `unsafe` Win32 FFI calls are isolated in this module with explicit `SAFETY:` invariants.
//! No credential values are ever logged or included in error messages.

use std::ptr;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_NOT_FOUND};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};

use crate::credential_storage::{
    decode_credential_blob, encode_credential_blob, format_target_name, zeroize_bytes,
};
use crate::microsoft_device::{AuthError, CredentialStore, SecretToken};

/// RAII wrapper ensuring buffers allocated by `CredReadW` are always released via `CredFree`.
struct CredPtr(*mut CREDENTIALW);

impl Drop for CredPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by a successful `CredReadW` call and has not been freed yet.
            unsafe {
                CredFree(self.0.cast());
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn map_win32_error(err: u32, op: &str) -> AuthError {
    match err {
        ERROR_ACCESS_DENIED => AuthError::AccessDenied(format!(
            "Windows Credential Manager denied access during {op}"
        )),
        other => AuthError::KeyringUnavailable(format!(
            "Windows Credential Manager {op} failed (Win32 error {other})"
        )),
    }
}

/// Native Windows Credential Manager store using `CRED_TYPE_GENERIC` and
/// `CRED_PERSIST_LOCAL_MACHINE`.
#[derive(Debug, Default)]
pub struct WindowsCredentialManager;

impl WindowsCredentialManager {
    pub fn new() -> Self {
        Self
    }
}

impl CredentialStore for WindowsCredentialManager {
    fn store(
        &self,
        account_key: &str,
        access: &SecretToken,
        refresh: Option<&SecretToken>,
    ) -> Result<(), AuthError> {
        let target = format_target_name(account_key)?;
        let mut target_w = to_wide_nul(&target);
        let mut blob = encode_credential_blob(access, refresh)?;
        if blob.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            zeroize_bytes(&mut blob);
            return Err(AuthError::InvalidResponse(
                "credential blob exceeds Windows CRED_MAX_CREDENTIAL_BLOB_SIZE".into(),
            ));
        }

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target_w.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: ptr::null_mut(),
        };

        // SAFETY: `target_w` is NUL-terminated UTF-16 and outlives the `CredWriteW` call;
        // `blob` is valid for `blob.len()` bytes and outlives the call; `cred` is fully initialized.
        let ok = unsafe { CredWriteW(&cred, 0) };
        zeroize_bytes(&mut blob);

        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
            let err = unsafe { GetLastError() };
            return Err(map_win32_error(err, "write"));
        }
        Ok(())
    }

    fn load(
        &self,
        account_key: &str,
    ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
        let target = format_target_name(account_key)?;
        let target_w = to_wide_nul(&target);
        let mut raw_ptr: *mut CREDENTIALW = ptr::null_mut();

        // SAFETY: `target_w` is NUL-terminated UTF-16; `raw_ptr` is a valid out-pointer.
        let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw_ptr) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(map_win32_error(err, "read"));
        }

        let _guard = CredPtr(raw_ptr);
        if raw_ptr.is_null() {
            return Err(AuthError::KeyringUnavailable(
                "Windows Credential Manager returned null credential pointer".into(),
            ));
        }

        // SAFETY: `raw_ptr` is non-null and initialized by `CredReadW` until `_guard` drops.
        let cred = unsafe { &*raw_ptr };
        let size = cred.CredentialBlobSize as usize;
        if size == 0 || cred.CredentialBlob.is_null() {
            return Err(AuthError::InvalidResponse(
                "stored credential blob is empty or missing".into(),
            ));
        }
        if size > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(AuthError::InvalidResponse(
                "stored credential blob exceeds maximum size".into(),
            ));
        }

        // SAFETY: `cred.CredentialBlob` is valid for `size` bytes while `_guard` is alive.
        let mut copy = unsafe { std::slice::from_raw_parts(cred.CredentialBlob, size) }.to_vec();
        let parsed = decode_credential_blob(&copy);
        zeroize_bytes(&mut copy);
        Ok(Some(parsed?))
    }

    fn delete(&self, account_key: &str) -> Result<(), AuthError> {
        let target = format_target_name(account_key)?;
        let target_w = to_wide_nul(&target);

        // SAFETY: `target_w` is NUL-terminated UTF-16 and outlives the `CredDeleteW` call.
        let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(map_win32_error(err, "delete"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct CleanupGuard<'a> {
        store: &'a WindowsCredentialManager,
        keys: Vec<String>,
    }

    impl Drop for CleanupGuard<'_> {
        fn drop(&mut self) {
            for k in &self.keys {
                let _ = self.store.delete(k);
            }
        }
    }

    #[test]
    fn windows_credman_roundtrip_isolation_and_delete() {
        let store = WindowsCredentialManager::new();
        let k1 = format!("test-{}", Uuid::new_v4());
        let k2 = format!("test-{}", Uuid::new_v4());
        let _cleanup = CleanupGuard {
            store: &store,
            keys: vec![k1.clone(), k2.clone()],
        };

        // Missing credential returns Ok(None), delete is idempotent.
        assert!(store.load(&k1).unwrap().is_none());
        store.delete(&k1).unwrap();

        // Store two distinct accounts and verify isolation.
        store
            .store(
                &k1,
                &SecretToken::new("access-one"),
                Some(&SecretToken::new("refresh-one")),
            )
            .unwrap();
        store
            .store(&k2, &SecretToken::new("access-two"), None)
            .unwrap();

        let (a1, r1) = store.load(&k1).unwrap().unwrap();
        assert_eq!(a1.expose(), "access-one");
        assert_eq!(r1.unwrap().expose(), "refresh-one");

        let (a2, r2) = store.load(&k2).unwrap().unwrap();
        assert_eq!(a2.expose(), "access-two");
        assert!(r2.is_none());

        // Deleting account 1 must not delete account 2.
        store.delete(&k1).unwrap();
        assert!(store.load(&k1).unwrap().is_none());
        assert!(store.load(&k2).unwrap().is_some());

        store.delete(&k2).unwrap();
        assert!(store.load(&k2).unwrap().is_none());
    }
}
