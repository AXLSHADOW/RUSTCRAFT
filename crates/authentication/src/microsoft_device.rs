use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Errors returned by the legitimate Microsoft OAuth2 device-code & Minecraft Services flow.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AuthError {
    #[error("Microsoft authentication client_id is not configured")]
    NotConfigured,
    #[error("Device code authorization is still pending")]
    AuthorizationPending,
    #[error("Authorization server requested slower polling")]
    SlowDown,
    #[error("Device code expired before user completed authorization")]
    DeviceCodeExpired,
    #[error("Access token expired and refresh failed: {0}")]
    TokenExpired(String),
    #[error("Authentication cancelled by user")]
    Cancelled,
    #[error("Microsoft sign-in timed out waiting for browser callback")]
    CallbackTimeout,
    #[error("OAuth callback state validation failed")]
    InvalidState,
    #[error("Microsoft authorization denied: {0}")]
    OAuthDenied(String),
    #[error("Your Microsoft account was authenticated, but it does not have a valid Minecraft: Java Edition entitlement.")]
    MissingEntitlement,
    #[error("Account does not have a Minecraft Java Edition profile")]
    MissingProfile,
    #[error("Secure OS credential storage is unavailable: {0}")]
    KeyringUnavailable(String),
    #[error("Secure OS credential storage access denied: {0}")]
    AccessDenied(String),
    #[error("Identity provider request failed: {0}")]
    Network(String),
    #[error("Invalid identity provider response: {0}")]
    InvalidResponse(String),
    #[error("Session server join rejected: {0}")]
    SessionJoinRejected(String),
}

/// Sensitive secret token wrapper that redacts its contents in `Debug` output
/// and wipes its heap buffer on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretToken(String);

impl SecretToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([REDACTED])")
    }
}

impl Drop for SecretToken {
    fn drop(&mut self) {
        // Safe best-effort zeroing of in-memory token bytes before deallocation.
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        for b in &mut bytes {
            *b = 0;
        }
        std::hint::black_box(&bytes);
    }
}

/// Non-secret device-code prompt shown to the user.
/// OUTPOST never asks for or stores a Microsoft password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}

/// OAuth2 token response (never serialized to plain-text config files).
#[derive(Debug, Clone)]
pub struct AuthTokens {
    pub access_token: SecretToken,
    pub refresh_token: Option<SecretToken>,
    pub expires_at: Instant,
}

impl AuthTokens {
    pub fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }
}

/// Authenticated Minecraft profile returned by Minecraft Services.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinecraftProfile {
    pub id: Uuid,
    pub name: String,
}

/// Explicit states for the device-code authentication lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFlowState {
    Idle,
    AwaitingUserCode,
    Polling,
    VerifyingEntitlement,
    FetchingProfile,
    Authenticated,
    Cancelled,
    Failed,
}

/// Credential storage abstraction.
/// Implementations must store tokens in an OS keyring / secure enclave, NEVER plain-text files.
pub trait CredentialStore: Send + Sync {
    fn store(
        &self,
        account_key: &str,
        access: &SecretToken,
        refresh: Option<&SecretToken>,
    ) -> Result<(), AuthError>;
    fn load(
        &self,
        account_key: &str,
    ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError>;
    fn delete(&self, account_key: &str) -> Result<(), AuthError>;
}

/// Fail-closed default when no OS keyring backend is linked/available.
/// Explicitly refuses to write tokens to plain-text disk files.
#[derive(Debug, Default)]
pub struct UnavailableOsKeyringStore;

impl CredentialStore for UnavailableOsKeyringStore {
    fn store(
        &self,
        _account_key: &str,
        _access: &SecretToken,
        _refresh: Option<&SecretToken>,
    ) -> Result<(), AuthError> {
        Err(AuthError::KeyringUnavailable(
            "OS credential manager integration is not enabled in this build; refusing plain-text storage".into(),
        ))
    }

    fn load(
        &self,
        _account_key: &str,
    ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
        Err(AuthError::KeyringUnavailable(
            "OS credential manager integration is not enabled in this build".into(),
        ))
    }

    fn delete(&self, _account_key: &str) -> Result<(), AuthError> {
        Err(AuthError::KeyringUnavailable(
            "OS credential manager integration is not enabled in this build".into(),
        ))
    }
}

/// Volatile in-memory credential store for tests and ephemeral single-session usage.
#[derive(Default)]
pub struct MemoryCredentialStore {
    inner: Arc<Mutex<HashMap<String, (SecretToken, Option<SecretToken>)>>>,
}

impl CredentialStore for MemoryCredentialStore {
    fn store(
        &self,
        account_key: &str,
        access: &SecretToken,
        refresh: Option<&SecretToken>,
    ) -> Result<(), AuthError> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| AuthError::KeyringUnavailable("store lock poisoned".into()))?;
        map.insert(account_key.to_owned(), (access.clone(), refresh.cloned()));
        Ok(())
    }

    fn load(
        &self,
        account_key: &str,
    ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
        let map = self
            .inner
            .lock()
            .map_err(|_| AuthError::KeyringUnavailable("store lock poisoned".into()))?;
        Ok(map.get(account_key).cloned())
    }

    fn delete(&self, account_key: &str) -> Result<(), AuthError> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| AuthError::KeyringUnavailable("store lock poisoned".into()))?;
        map.remove(account_key);
        Ok(())
    }
}

/// Injectable transport trait decoupling Microsoft/Minecraft HTTP API calls from
/// protocol codecs and enabling deterministic mock-provider unit tests.
pub trait AuthHttpTransport: Send + Sync {
    fn request_device_code(&self, client_id: &str) -> Result<DeviceCodePrompt, AuthError>;
    fn poll_device_token(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<AuthTokens, AuthError>;
    fn refresh_token(
        &self,
        client_id: &str,
        refresh_token: &SecretToken,
    ) -> Result<AuthTokens, AuthError>;
    fn check_mc_entitlement(&self, mc_access_token: &SecretToken) -> Result<bool, AuthError>;
    fn fetch_mc_profile(
        &self,
        mc_access_token: &SecretToken,
    ) -> Result<Option<MinecraftProfile>, AuthError>;
    fn join_session_server(
        &self,
        mc_access_token: &SecretToken,
        selected_profile: Uuid,
        server_hash: &str,
    ) -> Result<(), AuthError>;
}

/// Completed legitimate authenticated Minecraft session context.
#[derive(Debug, Clone)]
pub struct AuthenticatedSession {
    pub profile: MinecraftProfile,
    pub tokens: AuthTokens,
}

/// Orchestrates the Microsoft device-code -> entitlement -> profile -> session join lifecycle.
pub struct MicrosoftDeviceAuthClient<T: AuthHttpTransport> {
    client_id: String,
    transport: T,
    state: AuthFlowState,
    max_poll_attempts: u32,
}

impl<T: AuthHttpTransport> MicrosoftDeviceAuthClient<T> {
    pub fn new(client_id: impl Into<String>, transport: T) -> Result<Self, AuthError> {
        let client_id = client_id.into();
        if client_id.trim().is_empty() {
            return Err(AuthError::NotConfigured);
        }
        Ok(Self {
            client_id,
            transport,
            state: AuthFlowState::Idle,
            max_poll_attempts: 60,
        })
    }

    pub fn with_max_poll_attempts(mut self, max: u32) -> Self {
        self.max_poll_attempts = max.max(1);
        self
    }

    #[inline]
    pub fn state(&self) -> AuthFlowState {
        self.state
    }

    pub fn start_device_code(&mut self) -> Result<DeviceCodePrompt, AuthError> {
        let prompt = self
            .transport
            .request_device_code(&self.client_id)
            .map_err(|e| {
                self.state = AuthFlowState::Failed;
                e
            })?;
        self.state = AuthFlowState::AwaitingUserCode;
        Ok(prompt)
    }

    /// Completes device-code polling (respecting `max_poll_attempts` and cancellation),
    /// checks game ownership entitlement, and fetches the Minecraft profile.
    pub fn complete_login(
        &mut self,
        prompt: &DeviceCodePrompt,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<AuthenticatedSession, AuthError> {
        self.state = AuthFlowState::Polling;
        let mut tokens = None;
        for _ in 0..self.max_poll_attempts {
            if is_cancelled() {
                self.state = AuthFlowState::Cancelled;
                return Err(AuthError::Cancelled);
            }
            match self
                .transport
                .poll_device_token(&self.client_id, &prompt.device_code)
            {
                Ok(t) => {
                    tokens = Some(t);
                    break;
                }
                Err(AuthError::AuthorizationPending) | Err(AuthError::SlowDown) => continue,
                Err(e) => {
                    self.state = AuthFlowState::Failed;
                    return Err(e);
                }
            }
        }
        let tokens = tokens.ok_or_else(|| {
            self.state = AuthFlowState::Failed;
            AuthError::DeviceCodeExpired
        })?;

        self.verify_and_fetch_profile(tokens)
    }

    /// Ensures the access token is fresh (refreshing when expired), checks entitlement,
    /// and returns the profile.
    pub fn ensure_valid_session(
        &mut self,
        tokens: AuthTokens,
        now: Instant,
    ) -> Result<AuthenticatedSession, AuthError> {
        let valid_tokens = if tokens.is_expired(now) {
            let refresh = tokens.refresh_token.as_ref().ok_or_else(|| {
                self.state = AuthFlowState::Failed;
                AuthError::TokenExpired("no refresh token available".into())
            })?;
            self.transport
                .refresh_token(&self.client_id, refresh)
                .map_err(|e| {
                    self.state = AuthFlowState::Failed;
                    AuthError::TokenExpired(e.to_string())
                })?
        } else {
            tokens
        };
        self.verify_and_fetch_profile(valid_tokens)
    }

    fn verify_and_fetch_profile(
        &mut self,
        tokens: AuthTokens,
    ) -> Result<AuthenticatedSession, AuthError> {
        self.state = AuthFlowState::VerifyingEntitlement;
        let owns_game = self
            .transport
            .check_mc_entitlement(&tokens.access_token)
            .map_err(|e| {
                self.state = AuthFlowState::Failed;
                e
            })?;
        if !owns_game {
            self.state = AuthFlowState::Failed;
            return Err(AuthError::MissingEntitlement);
        }

        self.state = AuthFlowState::FetchingProfile;
        let profile = self
            .transport
            .fetch_mc_profile(&tokens.access_token)
            .map_err(|e| {
                self.state = AuthFlowState::Failed;
                e
            })?
            .ok_or_else(|| {
                self.state = AuthFlowState::Failed;
                AuthError::MissingProfile
            })?;

        self.state = AuthFlowState::Authenticated;
        Ok(AuthenticatedSession { profile, tokens })
    }

    /// Performs the Mojang/Minecraft session server join call after encryption negotiation.
    pub fn join_server(
        &self,
        session: &AuthenticatedSession,
        server_hash: &str,
    ) -> Result<(), AuthError> {
        if server_hash.trim().is_empty() {
            return Err(AuthError::SessionJoinRejected(
                "server hash cannot be empty".into(),
            ));
        }
        self.transport.join_session_server(
            &session.tokens.access_token,
            session.profile.id,
            server_hash,
        )
    }
}

/// Helper building an `AuthTokens` value expiring after `expires_in`.
pub fn tokens_with_ttl(
    access: impl Into<String>,
    refresh: Option<String>,
    expires_in: Duration,
) -> AuthTokens {
    AuthTokens {
        access_token: SecretToken::new(access),
        refresh_token: refresh.map(SecretToken::new),
        expires_at: Instant::now() + expires_in,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockTransport {
        polls: Mutex<VecDeque<Result<AuthTokens, AuthError>>>,
        refresh_result: Result<AuthTokens, AuthError>,
        entitled: bool,
        profile: Option<MinecraftProfile>,
        join_result: Result<(), AuthError>,
        device_err: Option<AuthError>,
    }

    impl Default for MockTransport {
        fn default() -> Self {
            Self {
                polls: Mutex::new(VecDeque::new()),
                refresh_result: Err(AuthError::Network("refresh failed".into())),
                entitled: true,
                profile: Some(MinecraftProfile {
                    id: Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
                    name: "TestPlayer".into(),
                }),
                join_result: Ok(()),
                device_err: None,
            }
        }
    }

    impl AuthHttpTransport for MockTransport {
        fn request_device_code(&self, _client_id: &str) -> Result<DeviceCodePrompt, AuthError> {
            if let Some(err) = &self.device_err {
                return Err(err.clone());
            }
            Ok(DeviceCodePrompt {
                device_code: "dev-code-123".into(),
                user_code: "ABCD-EFGH".into(),
                verification_uri: "https://microsoft.com/link".into(),
                expires_in_secs: 900,
                interval_secs: 5,
            })
        }

        fn poll_device_token(
            &self,
            _client_id: &str,
            _device_code: &str,
        ) -> Result<AuthTokens, AuthError> {
            self.polls
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(AuthError::DeviceCodeExpired))
        }

        fn refresh_token(
            &self,
            _client_id: &str,
            _refresh_token: &SecretToken,
        ) -> Result<AuthTokens, AuthError> {
            self.refresh_result.clone()
        }

        fn check_mc_entitlement(&self, _mc_access_token: &SecretToken) -> Result<bool, AuthError> {
            Ok(self.entitled)
        }

        fn fetch_mc_profile(
            &self,
            _mc_access_token: &SecretToken,
        ) -> Result<Option<MinecraftProfile>, AuthError> {
            Ok(self.profile.clone())
        }

        fn join_session_server(
            &self,
            _mc_access_token: &SecretToken,
            _selected_profile: Uuid,
            _server_hash: &str,
        ) -> Result<(), AuthError> {
            self.join_result.clone()
        }
    }

    #[test]
    fn secret_token_redacts_debug_output() {
        let tok = SecretToken::new("super-secret-value");
        let dbg = format!("{tok:?}");
        assert!(!dbg.contains("super-secret-value"));
        assert!(dbg.contains("REDACTED"));
    }

    #[test]
    fn device_code_flow_handles_pending_then_success_and_join() {
        let mock = MockTransport::default();
        mock.polls
            .lock()
            .unwrap()
            .push_back(Err(AuthError::AuthorizationPending));
        mock.polls
            .lock()
            .unwrap()
            .push_back(Err(AuthError::SlowDown));
        mock.polls.lock().unwrap().push_back(Ok(tokens_with_ttl(
            "mock-access",
            Some("mock-refresh".into()),
            Duration::from_secs(3600),
        )));

        let mut client = MicrosoftDeviceAuthClient::new("test-client-id", mock).unwrap();
        let prompt = client.start_device_code().unwrap();
        assert_eq!(client.state(), AuthFlowState::AwaitingUserCode);
        let session = client.complete_login(&prompt, &|| false).unwrap();
        assert_eq!(client.state(), AuthFlowState::Authenticated);
        assert_eq!(session.profile.name, "TestPlayer");
        assert!(client
            .join_server(&session, "-7c9d5b0044c130109a5d7b5fbd5c3e7b000045a")
            .is_ok());
    }

    #[test]
    fn device_code_flow_handles_cancellation_and_expiration() {
        let mock = MockTransport::default();
        mock.polls
            .lock()
            .unwrap()
            .push_back(Err(AuthError::AuthorizationPending));
        let mut client = MicrosoftDeviceAuthClient::new("test-client-id", mock)
            .unwrap()
            .with_max_poll_attempts(5);
        let prompt = client.start_device_code().unwrap();
        assert_eq!(
            client.complete_login(&prompt, &|| true).unwrap_err(),
            AuthError::Cancelled
        );
        assert_eq!(client.state(), AuthFlowState::Cancelled);

        let mock2 = MockTransport::default();
        let mut client2 = MicrosoftDeviceAuthClient::new("test-client-id", mock2)
            .unwrap()
            .with_max_poll_attempts(2);
        let prompt2 = client2.start_device_code().unwrap();
        assert_eq!(
            client2.complete_login(&prompt2, &|| false).unwrap_err(),
            AuthError::DeviceCodeExpired
        );
    }

    #[test]
    fn handles_missing_entitlement_missing_profile_expired_token_and_network_error() {
        // Missing entitlement
        let mock = MockTransport {
            entitled: false,
            ..Default::default()
        };
        mock.polls.lock().unwrap().push_back(Ok(tokens_with_ttl(
            "a",
            None,
            Duration::from_secs(60),
        )));
        let mut c = MicrosoftDeviceAuthClient::new("cid", mock).unwrap();
        let p = c.start_device_code().unwrap();
        assert_eq!(
            c.complete_login(&p, &|| false).unwrap_err(),
            AuthError::MissingEntitlement
        );

        // Missing profile
        let mock = MockTransport {
            profile: None,
            ..Default::default()
        };
        mock.polls.lock().unwrap().push_back(Ok(tokens_with_ttl(
            "a",
            None,
            Duration::from_secs(60),
        )));
        let mut c = MicrosoftDeviceAuthClient::new("cid", mock).unwrap();
        let p = c.start_device_code().unwrap();
        assert_eq!(
            c.complete_login(&p, &|| false).unwrap_err(),
            AuthError::MissingProfile
        );

        // Expired token + refresh failure
        let mock = MockTransport::default();
        let mut c = MicrosoftDeviceAuthClient::new("cid", mock).unwrap();
        let expired = AuthTokens {
            access_token: SecretToken::new("old"),
            refresh_token: Some(SecretToken::new("ref")),
            expires_at: Instant::now() - Duration::from_secs(1),
        };
        assert!(matches!(
            c.ensure_valid_session(expired, Instant::now()),
            Err(AuthError::TokenExpired(_))
        ));

        // Network failure during initiation
        let mock = MockTransport {
            device_err: Some(AuthError::Network("timeout".into())),
            ..Default::default()
        };
        let mut c = MicrosoftDeviceAuthClient::new("cid", mock).unwrap();
        assert_eq!(
            c.start_device_code().unwrap_err(),
            AuthError::Network("timeout".into())
        );
    }

    #[test]
    fn credential_store_fails_closed_when_os_keyring_unavailable() {
        let store = UnavailableOsKeyringStore;
        let tok = SecretToken::new("abc");
        assert!(matches!(
            store.store("acct", &tok, None),
            Err(AuthError::KeyringUnavailable(_))
        ));
        assert!(matches!(
            store.load("acct"),
            Err(AuthError::KeyringUnavailable(_))
        ));

        let mem = MemoryCredentialStore::default();
        mem.store("acct", &tok, None).unwrap();
        assert_eq!(mem.load("acct").unwrap().unwrap().0.expose(), "abc");
        mem.delete("acct").unwrap();
        assert!(mem.load("acct").unwrap().is_none());
    }

    #[test]
    fn credential_store_covers_save_retrieve_refresh_delete_missing_and_access_denied() {
        struct DeniedStore;
        impl CredentialStore for DeniedStore {
            fn store(
                &self,
                _account_key: &str,
                _access: &SecretToken,
                _refresh: Option<&SecretToken>,
            ) -> Result<(), AuthError> {
                Err(AuthError::AccessDenied("permission denied by OS".into()))
            }
            fn load(
                &self,
                _account_key: &str,
            ) -> Result<Option<(SecretToken, Option<SecretToken>)>, AuthError> {
                Err(AuthError::AccessDenied("permission denied by OS".into()))
            }
            fn delete(&self, _account_key: &str) -> Result<(), AuthError> {
                Err(AuthError::AccessDenied("permission denied by OS".into()))
            }
        }

        let mem = MemoryCredentialStore::default();
        // Missing credential
        assert!(mem.load("missing").unwrap().is_none());

        // Save & retrieve
        let initial = SecretToken::new("access-v1");
        let refresh = SecretToken::new("refresh-v1");
        mem.store("acct", &initial, Some(&refresh)).unwrap();
        let (got_access, got_refresh) = mem.load("acct").unwrap().unwrap();
        assert_eq!(got_access.expose(), "access-v1");
        assert_eq!(got_refresh.unwrap().expose(), "refresh-v1");

        // Refresh (replace existing credential)
        let refreshed = SecretToken::new("access-v2");
        let refresh_v2 = SecretToken::new("refresh-v2");
        mem.store("acct", &refreshed, Some(&refresh_v2)).unwrap();
        let (got_access, got_refresh) = mem.load("acct").unwrap().unwrap();
        assert_eq!(got_access.expose(), "access-v2");
        assert_eq!(got_refresh.unwrap().expose(), "refresh-v2");

        // Delete
        mem.delete("acct").unwrap();
        assert!(mem.load("acct").unwrap().is_none());

        // Access denied
        let denied = DeniedStore;
        assert!(matches!(
            denied.store("acct", &initial, None),
            Err(AuthError::AccessDenied(_))
        ));
        assert!(matches!(
            denied.load("acct"),
            Err(AuthError::AccessDenied(_))
        ));
        assert!(matches!(
            denied.delete("acct"),
            Err(AuthError::AccessDenied(_))
        ));
    }
}
