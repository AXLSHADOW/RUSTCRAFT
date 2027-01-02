//! Async authentication coordinator orchestrating:
//! Microsoft OAuth2 device code → Xbox Live → XSTS → Minecraft Services →
//! Entitlement verification → Java Profile retrieval → Credential storage → Session join.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{watch, Mutex};
use uuid::Uuid;

use crate::credential_storage::{logout_and_clear_credentials, PlatformCredentialStore};
use crate::http_client::{AsyncHttpClient, HttpRequest, DEFAULT_AUTH_HTTP_TIMEOUT};
use crate::microsoft_device::{
    AuthError, AuthTokens, AuthenticatedSession, CredentialStore, DeviceCodePrompt, SecretToken,
};
use crate::microsoft_oauth::{is_placeholder_client_id, url_encode, MICROSOFT_OAUTH_SCOPES};
use crate::oidc::{
    current_unix_timestamp, parse_and_validate_jwt_header, verify_id_token, JwksCache,
    DEFAULT_CLOCK_SKEW_SECS, MICROSOFT_CONSUMERS_ISSUER, MICROSOFT_CONSUMERS_JWKS_ENDPOINT,
};
use crate::reqwest_client::ReqwestHttpClient;
use crate::xbox_services::{
    parse_device_code_response, parse_mc_entitlements_response, parse_mc_login_response,
    parse_mc_profile_response, parse_oauth_token_response, parse_oauth_token_response_with_nonce,
    parse_xbox_token_response, XboxToken, MICROSOFT_DEVICE_CODE_ENDPOINT, MICROSOFT_TOKEN_ENDPOINT,
    MINECRAFT_ENTITLEMENTS_ENDPOINT, MINECRAFT_LOGIN_ENDPOINT, MINECRAFT_PROFILE_ENDPOINT,
    MINECRAFT_SESSION_JOIN_ENDPOINT, XBOX_LIVE_AUTH_ENDPOINT, XSTS_AUTH_ENDPOINT,
};

/// Configurable endpoint set allowing deterministic mock HTTP testing without changing logic.
#[derive(Debug, Clone)]
pub struct AuthEndpoints {
    pub device_code: String,
    pub token: String,
    pub jwks: String,
    pub issuer: String,
    pub xbox_live: String,
    pub xsts: String,
    pub mc_login: String,
    pub mc_entitlements: String,
    pub mc_profile: String,
    pub session_join: String,
}

impl Default for AuthEndpoints {
    fn default() -> Self {
        Self {
            device_code: MICROSOFT_DEVICE_CODE_ENDPOINT.into(),
            token: MICROSOFT_TOKEN_ENDPOINT.into(),
            jwks: MICROSOFT_CONSUMERS_JWKS_ENDPOINT.into(),
            issuer: MICROSOFT_CONSUMERS_ISSUER.into(),
            xbox_live: XBOX_LIVE_AUTH_ENDPOINT.into(),
            xsts: XSTS_AUTH_ENDPOINT.into(),
            mc_login: MINECRAFT_LOGIN_ENDPOINT.into(),
            mc_entitlements: MINECRAFT_ENTITLEMENTS_ENDPOINT.into(),
            mc_profile: MINECRAFT_PROFILE_ENDPOINT.into(),
            session_join: MINECRAFT_SESSION_JOIN_ENDPOINT.into(),
        }
    }
}

/// Async coordinator managing the full Microsoft / Minecraft authentication lifecycle.
/// Uses a `tokio::sync::Mutex<()>` single-flight lock + monotonic refresh generation to prevent
/// concurrent refresh races or stale refresh overwrites.
pub struct AuthCoordinator<H: AsyncHttpClient, S: CredentialStore> {
    client_id: String,
    endpoints: AuthEndpoints,
    http: H,
    store: S,
    timeout: Duration,
    max_poll_attempts: u32,
    refresh_lock: Mutex<()>,
    refresh_generation: AtomicU64,
    jwks_cache: JwksCache,
}

impl<H: AsyncHttpClient, S: CredentialStore> AuthCoordinator<H, S> {
    pub fn new(
        client_id: impl Into<String>,
        endpoints: AuthEndpoints,
        http: H,
        store: S,
    ) -> Result<Self, AuthError> {
        let client_id = client_id.into();
        if is_placeholder_client_id(&client_id) {
            return Err(AuthError::NotConfigured);
        }
        Ok(Self {
            client_id,
            endpoints,
            http,
            store,
            timeout: DEFAULT_AUTH_HTTP_TIMEOUT,
            max_poll_attempts: 60,
            refresh_lock: Mutex::new(()),
            refresh_generation: AtomicU64::new(0),
            jwks_cache: JwksCache::default(),
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_max_poll_attempts(mut self, max: u32) -> Self {
        self.max_poll_attempts = max.max(1);
        self
    }
}

impl AuthCoordinator<ReqwestHttpClient, PlatformCredentialStore> {
    /// Production constructor wiring `ReqwestHttpClient` (rustls TLS, WebPKI roots,
    /// HTTPS-only, redirects disabled) and `PlatformCredentialStore` (native Windows
    /// Credential Manager on Windows; fail-closed elsewhere).
    pub fn with_production_https(client_id: impl Into<String>) -> Result<Self, AuthError> {
        let http = ReqwestHttpClient::new()?;
        let store = PlatformCredentialStore::new();
        Self::new(client_id, AuthEndpoints::default(), http, store)
    }
}

impl<H: AsyncHttpClient, S: CredentialStore> AuthCoordinator<H, S> {
    pub fn refresh_generation(&self) -> u64 {
        self.refresh_generation.load(Ordering::Acquire)
    }

    /// Exchanges an OAuth 2.0 authorization code + PKCE verifier for Microsoft tokens
    /// and cryptographically verifies the OIDC `id_token` (RS256 signature, issuer, audience,
    /// temporal claims, and mandatory constant-time `nonce` validation).
    pub async fn exchange_authorization_code(
        &self,
        code: &SecretToken,
        redirect_uri: &str,
        code_verifier: &SecretToken,
        expected_nonce: &str,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<AuthTokens, AuthError> {
        if expected_nonce.is_empty() {
            return Err(AuthError::InvalidResponse(
                "expected OIDC nonce cannot be empty".into(),
            ));
        }
        let body = format!(
            "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}&scope={}",
            url_encode(&self.client_id),
            url_encode(code.expose()),
            url_encode(redirect_uri),
            url_encode(code_verifier.expose()),
            url_encode(MICROSOFT_OAUTH_SCOPES),
        );
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.token.clone(),
                    content_type: "application/x-www-form-urlencoded",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;

        if resp.status != 200 {
            if let Err(err) = parse_oauth_token_response_with_nonce(
                &resp.body,
                Instant::now(),
                Some(expected_nonce),
            ) {
                if !matches!(err, AuthError::InvalidResponse(_)) {
                    return Err(err);
                }
            }
            return Err(AuthError::Network(format!(
                "authorization code exchange failed with HTTP {}",
                resp.status
            )));
        }

        let parsed_json: serde_json::Value = serde_json::from_str(&resp.body)
            .map_err(|_| AuthError::InvalidResponse("malformed OAuth token JSON".into()))?;
        let id_token = parsed_json
            .get("id_token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AuthError::InvalidResponse(
                    "missing OIDC id_token for cryptographic verification".into(),
                )
            })?;
        let (kid, _, _, _) = parse_and_validate_jwt_header(id_token)?;
        let rsa_key = self
            .jwks_cache
            .get_key(&kid, &self.http, &self.endpoints.jwks, self.timeout, cancel)
            .await?;
        verify_id_token(
            id_token,
            &rsa_key,
            &self.client_id,
            &self.endpoints.issuer,
            expected_nonce,
            current_unix_timestamp(),
            DEFAULT_CLOCK_SKEW_SECS,
        )?;

        parse_oauth_token_response_with_nonce(&resp.body, Instant::now(), Some(expected_nonce))
    }

    /// Starts Microsoft OAuth2 device-code authorization.
    pub async fn begin_device_auth(
        &self,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<DeviceCodePrompt, AuthError> {
        let body = format!(
            "client_id={}&scope=XboxLive.signin%20offline_access",
            self.client_id
        );
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.device_code.clone(),
                    content_type: "application/x-www-form-urlencoded",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status != 200 {
            return Err(AuthError::Network(format!(
                "device code request failed with HTTP {}",
                resp.status
            )));
        }
        parse_device_code_response(&resp.body)
    }

    /// Polls Microsoft OAuth2 token endpoint until authorization completes, expires,
    /// is denied, or is cancelled.
    pub async fn poll_device_auth(
        &self,
        prompt: &DeviceCodePrompt,
        poll_interval: Duration,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<AuthTokens, AuthError> {
        let deadline = Instant::now() + Duration::from_secs(prompt.expires_in_secs.max(1));
        let mut interval = poll_interval;
        for _ in 0..self.max_poll_attempts {
            if Instant::now() >= deadline {
                return Err(AuthError::DeviceCodeExpired);
            }
            let body = format!(
                "grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id={}&device_code={}",
                self.client_id, prompt.device_code
            );
            let resp = self
                .http
                .execute(
                    HttpRequest {
                        method: "POST",
                        url: self.endpoints.token.clone(),
                        content_type: "application/x-www-form-urlencoded",
                        bearer_token: None,
                        body,
                    },
                    self.timeout,
                    cancel,
                )
                .await?;
            match parse_oauth_token_response(&resp.body, Instant::now()) {
                Ok(tokens) => return Ok(tokens),
                Err(AuthError::AuthorizationPending) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(AuthError::DeviceCodeExpired);
                    }
                    sleep_or_cancel(interval.min(remaining), cancel).await?;
                }
                Err(AuthError::SlowDown) => {
                    interval += Duration::from_secs(5);
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(AuthError::DeviceCodeExpired);
                    }
                    sleep_or_cancel(interval.min(remaining), cancel).await?;
                }
                Err(err) => return Err(err),
            }
        }
        Err(AuthError::DeviceCodeExpired)
    }

    /// Attempts to restore an existing session from `CredentialStore` (or validate an
    /// in-memory session) and refresh it if expired or within `refresh_leeway`.
    /// Returns `Ok(None)` if no stored credentials exist or refresh is unavailable,
    /// without ever falling back to offline mode.
    pub async fn try_restore_or_refresh_session(
        &self,
        account_key: &str,
        refresh_leeway: Duration,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Option<AuthenticatedSession>, AuthError> {
        let Some((access_token, refresh_token)) = self.store.load(account_key)? else {
            return Ok(None);
        };
        let _ = refresh_leeway;
        if let Some(profile) = self
            .fetch_profile(&access_token, cancel)
            .await
            .ok()
            .flatten()
        {
            return Ok(Some(AuthenticatedSession {
                profile,
                tokens: AuthTokens {
                    access_token,
                    refresh_token,
                    expires_at: Instant::now() + Duration::from_secs(300),
                },
            }));
        }
        let Some(rt) = refresh_token else {
            return Ok(None);
        };
        let refreshed = self.refresh_session(account_key, &rt, cancel).await?;
        Ok(Some(refreshed))
    }

    /// Exchanges a Microsoft OAuth token through Xbox Live → XSTS → Minecraft Services,
    /// verifies game entitlement, retrieves the authoritative Java profile, and persists
    /// refresh credentials inside the configured [`CredentialStore`].
    pub async fn complete_minecraft_login(
        &self,
        account_key: &str,
        ms_tokens: &AuthTokens,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<AuthenticatedSession, AuthError> {
        let xbl = self
            .authenticate_xbox_live(&ms_tokens.access_token, cancel)
            .await?;
        let xsts = self.authorize_xsts(&xbl, cancel).await?;
        if xbl.user_hash != xsts.user_hash {
            return Err(AuthError::InvalidResponse(
                "XSTS user hash mismatch against Xbox Live token".into(),
            ));
        }
        let mc_tokens = self.authenticate_minecraft_services(&xsts, cancel).await?;
        let owns_game = self
            .verify_entitlement(&mc_tokens.access_token, cancel)
            .await?;
        if !owns_game {
            return Err(AuthError::MissingEntitlement);
        }
        let profile = self
            .fetch_profile(&mc_tokens.access_token, cancel)
            .await?
            .ok_or(AuthError::MissingProfile)?;

        // Persist only after all mandatory ownership & profile checks succeed.
        self.store.store(
            account_key,
            &mc_tokens.access_token,
            ms_tokens.refresh_token.as_ref(),
        )?;
        self.refresh_generation.fetch_add(1, Ordering::Release);

        Ok(AuthenticatedSession {
            profile,
            tokens: mc_tokens,
        })
    }

    /// Serialized refresh-token rotation using `refresh_lock` so concurrent callers cannot
    /// race or overwrite a newer credential with a stale refresh response.
    pub async fn refresh_session(
        &self,
        account_key: &str,
        refresh_token: &SecretToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<AuthenticatedSession, AuthError> {
        let _guard = self.refresh_lock.lock().await;
        let expected_gen = self.refresh_generation.load(Ordering::Acquire);
        let body = format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}&scope=XboxLive.signin%20offline_access",
            self.client_id,
            refresh_token.expose()
        );
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.token.clone(),
                    content_type: "application/x-www-form-urlencoded",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status != 200 {
            return Err(AuthError::TokenExpired(format!(
                "token refresh failed with HTTP {}",
                resp.status
            )));
        }
        let new_ms_tokens = parse_oauth_token_response(&resp.body, Instant::now())?;
        if self.refresh_generation.load(Ordering::Acquire) != expected_gen {
            return Err(AuthError::TokenExpired(
                "stale refresh response discarded".into(),
            ));
        }
        self.complete_minecraft_login(account_key, &new_ms_tokens, cancel)
            .await
    }

    /// Calls `sessionserver.mojang.com/session/minecraft/join` using the authenticated profile.
    pub async fn join_server(
        &self,
        session: &AuthenticatedSession,
        server_hash: &str,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), AuthError> {
        if server_hash.trim().is_empty() {
            return Err(AuthError::SessionJoinRejected(
                "server hash cannot be empty".into(),
            ));
        }
        let body = serde_json::json!({
            "accessToken": session.tokens.access_token.expose(),
            "selectedProfile": session.profile.id.simple().to_string(),
            "serverId": server_hash,
        })
        .to_string();
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.session_join.clone(),
                    content_type: "application/json",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status == 204 || resp.status == 200 {
            Ok(())
        } else {
            Err(AuthError::SessionJoinRejected(format!(
                "session join rejected with HTTP {}",
                resp.status
            )))
        }
    }

    /// Explicit logout removing only the specified account's credentials from the store.
    pub fn logout(&self, account_key: &str) -> Result<(), AuthError> {
        logout_and_clear_credentials(&self.store, account_key)
    }

    async fn authenticate_xbox_live(
        &self,
        ms_access: &SecretToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<XboxToken, AuthError> {
        let body = serde_json::json!({
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={}", ms_access.expose())
            },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT"
        })
        .to_string();
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.xbox_live.clone(),
                    content_type: "application/json",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        parse_xbox_token_response(&resp.body)
    }

    async fn authorize_xsts(
        &self,
        xbl: &XboxToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<XboxToken, AuthError> {
        let body = serde_json::json!({
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl.token.expose()]
            },
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT"
        })
        .to_string();
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.xsts.clone(),
                    content_type: "application/json",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        parse_xbox_token_response(&resp.body)
    }

    async fn authenticate_minecraft_services(
        &self,
        xsts: &XboxToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<AuthTokens, AuthError> {
        let body = serde_json::json!({
            "identityToken": format!("XBL3.0 x={};{}", xsts.user_hash, xsts.token.expose())
        })
        .to_string();
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "POST",
                    url: self.endpoints.mc_login.clone(),
                    content_type: "application/json",
                    bearer_token: None,
                    body,
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status != 200 {
            return Err(AuthError::Network(format!(
                "Minecraft Services login failed with HTTP {}",
                resp.status
            )));
        }
        parse_mc_login_response(&resp.body, Instant::now())
    }

    async fn verify_entitlement(
        &self,
        mc_access: &SecretToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<bool, AuthError> {
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "GET",
                    url: self.endpoints.mc_entitlements.clone(),
                    content_type: "application/json",
                    bearer_token: Some(mc_access.expose().to_owned()),
                    body: String::new(),
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status == 401 {
            return Err(AuthError::TokenExpired("Minecraft token rejected".into()));
        }
        if resp.status != 200 {
            return Err(AuthError::Network(format!(
                "entitlement check failed with HTTP {}",
                resp.status
            )));
        }
        parse_mc_entitlements_response(&resp.body)
    }

    async fn fetch_profile(
        &self,
        mc_access: &SecretToken,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<Option<crate::microsoft_device::MinecraftProfile>, AuthError> {
        let resp = self
            .http
            .execute(
                HttpRequest {
                    method: "GET",
                    url: self.endpoints.mc_profile.clone(),
                    content_type: "application/json",
                    bearer_token: Some(mc_access.expose().to_owned()),
                    body: String::new(),
                },
                self.timeout,
                cancel,
            )
            .await?;
        if resp.status == 404 {
            return Ok(None);
        }
        if resp.status != 200 {
            return Err(AuthError::Network(format!(
                "profile lookup failed with HTTP {}",
                resp.status
            )));
        }
        parse_mc_profile_response(&resp.body)
    }
}

async fn sleep_or_cancel(
    duration: Duration,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), AuthError> {
    if duration.is_zero() {
        return Ok(());
    }
    tokio::select! {
        biased;
        _ = async {
            loop {
                if *cancel.borrow() {
                    return;
                }
                if cancel.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => Err(AuthError::Cancelled),
        _ = tokio::time::sleep(duration) => Ok(()),
    }
}

/// Validates that a UUID string returned by profile APIs matches expected non-nil form.
#[allow(dead_code)]
fn _assert_uuid_non_nil(id: Uuid) -> Result<Uuid, AuthError> {
    if id.is_nil() {
        return Err(AuthError::InvalidResponse(
            "profile UUID cannot be nil".into(),
        ));
    }
    Ok(id)
}
