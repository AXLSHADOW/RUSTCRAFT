//! Official Microsoft / Minecraft: Java Edition account management for OUTPOST Launcher.
//!
//! Public profile metadata is persisted in `accounts.json`; OAuth/Minecraft tokens are
//! stored exclusively in Windows Credential Manager via `outpost-authentication`.

use std::path::Path;
use std::time::Duration;

use outpost_authentication::auth_coordinator::AuthCoordinator;
use outpost_authentication::credential_storage::PlatformCredentialStore;
use outpost_authentication::microsoft_device::{
    AuthError, AuthenticatedSession, CredentialStore, DeviceCodePrompt,
};
use outpost_authentication::microsoft_oauth::{
    validate_ms_client_id, BrowserAuthTransaction, LoopbackCallbackListener,
    DEFAULT_CALLBACK_TIMEOUT,
};
use outpost_authentication::provider::{AuthProviderConfig, AuthProviderStatus};
use outpost_authentication::reqwest_client::ReqwestHttpClient;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

/// Explicitly distinguishes authenticated online Microsoft sessions from offline
/// sessions backed by previously verified local account metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchAuthMode {
    OnlineMicrosoft,
    OfflineCachedSession,
}

impl LaunchAuthMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnlineMicrosoft => "Online (Authenticated Microsoft Account)",
            Self::OfflineCachedSession => "Offline (Previously Verified Local Profile)",
        }
    }
}

/// Evaluates whether an offline launch is legitimately permitted using only cached
/// metadata from a prior authenticated session. Never fabricates UUIDs or bypasses
/// Minecraft: Java Edition ownership verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflineLaunchEligibility {
    /// A prior legitimate Microsoft session cached a valid profile with verified ownership.
    EligibleFromCachedSession { username: String, uuid: Uuid },
    /// No previously authenticated account exists in local state.
    NotEligibleNoPriorAuth,
    /// A cached account exists, but ownership of Minecraft: Java Edition was not verified.
    NotEligibleMissingOwnership,
    /// A cached account exists, but its username or UUID metadata is missing/invalid.
    NotEligibleMissingCachedProfile,
}

impl OfflineLaunchEligibility {
    pub fn is_eligible(&self) -> bool {
        matches!(self, Self::EligibleFromCachedSession { .. })
    }

    pub fn summary(&self) -> &'static str {
        match self {
            Self::EligibleFromCachedSession { .. } => {
                "Eligible for offline single-player (cached verified profile)"
            }
            Self::NotEligibleNoPriorAuth => {
                "Not eligible: sign in online once with a Microsoft account that owns Minecraft: Java Edition"
            }
            Self::NotEligibleMissingOwnership => {
                "Not eligible: cached account has not verified Minecraft: Java Edition ownership"
            }
            Self::NotEligibleMissingCachedProfile => {
                "Not eligible: cached profile metadata is incomplete or invalid"
            }
        }
    }

    pub fn guidance(&self) -> &'static str {
        match self {
            Self::EligibleFromCachedSession { .. } => {
                "You can manage and verify local installations offline. Online-mode multiplayer servers still require an active authenticated Microsoft session."
            }
            Self::NotEligibleNoPriorAuth => {
                "OUTPOST never fabricates player identities or bypasses Minecraft licensing. Authenticate online once when Microsoft sign-in is enabled to cache a legitimate profile."
            }
            Self::NotEligibleMissingOwnership => {
                "Re-authenticate online with a Microsoft account that owns Minecraft: Java Edition before launching."
            }
            Self::NotEligibleMissingCachedProfile => {
                "Cached account metadata is missing a valid username or UUID. Re-authenticate online to refresh your profile."
            }
        }
    }
}

/// Evaluates offline launch eligibility strictly from local cached account metadata.
pub fn evaluate_offline_launch_eligibility(
    account: Option<&OutpostAccountSummary>,
) -> OfflineLaunchEligibility {
    let Some(acc) = account else {
        return OfflineLaunchEligibility::NotEligibleNoPriorAuth;
    };
    if !acc.owns_java_edition {
        return OfflineLaunchEligibility::NotEligibleMissingOwnership;
    }
    if acc.username.trim().is_empty() || acc.uuid.is_nil() {
        return OfflineLaunchEligibility::NotEligibleMissingCachedProfile;
    }
    OfflineLaunchEligibility::EligibleFromCachedSession {
        username: acc.username.clone(),
        uuid: acc.uuid,
    }
}

/// Evaluates the Microsoft authentication provider status using the centralized config toggle.
/// Never performs network calls and never requires a Client ID when disabled.
pub fn microsoft_provider_status(
    microsoft_enabled: bool,
    config_client_id: Option<&str>,
) -> AuthProviderStatus {
    let provider_cfg = AuthProviderConfig::from_setting(microsoft_enabled);
    let has_valid_client_id = resolve_ms_client_id_with_config(config_client_id).is_ok();
    provider_cfg.microsoft_status(has_valid_client_id)
}

/// Summarizes what multiplayer workflows are available for a given launch mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiplayerCompatibility {
    pub single_player: bool,
    pub online_mode_servers: bool,
    pub offline_mode_servers: bool,
    pub lan_multiplayer: bool,
}

impl MultiplayerCompatibility {
    pub fn for_mode(mode: LaunchAuthMode) -> Self {
        match mode {
            LaunchAuthMode::OnlineMicrosoft => Self {
                single_player: true,
                online_mode_servers: true,
                offline_mode_servers: true,
                lan_multiplayer: true,
            },
            LaunchAuthMode::OfflineCachedSession => Self {
                single_player: true,
                online_mode_servers: false,
                offline_mode_servers: true,
                lan_multiplayer: true,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutpostAccountSummary {
    pub account_key: String,
    pub username: String,
    pub uuid: Uuid,
    pub owns_java_edition: bool,
    pub expires_at_unix: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutpostAccountRegistry {
    pub active_account_key: Option<String>,
    pub accounts: Vec<OutpostAccountSummary>,
}

impl OutpostAccountRegistry {
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut reg: Self = serde_json::from_str(&raw).unwrap_or_default();
        if let Some(ref key) = reg.active_account_key {
            if !reg.accounts.iter().any(|a| &a.account_key == key) {
                reg.active_account_key = reg.accounts.first().map(|a| a.account_key.clone());
            }
        }
        reg
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn upsert(&mut self, summary: OutpostAccountSummary) {
        if let Some(existing) = self
            .accounts
            .iter_mut()
            .find(|a| a.account_key == summary.account_key)
        {
            *existing = summary.clone();
        } else {
            self.accounts.push(summary.clone());
        }
        self.active_account_key = Some(summary.account_key);
    }

    pub fn remove(&mut self, account_key: &str) {
        self.accounts.retain(|a| a.account_key != account_key);
        if self.active_account_key.as_deref() == Some(account_key) {
            self.active_account_key = self.accounts.first().map(|a| a.account_key.clone());
        }
    }

    pub fn switch_active(&mut self, account_key: &str) -> bool {
        if self.accounts.iter().any(|a| a.account_key == account_key) {
            self.active_account_key = Some(account_key.to_owned());
            true
        } else {
            false
        }
    }

    pub fn active(&self) -> Option<&OutpostAccountSummary> {
        let key = self.active_account_key.as_deref()?;
        self.accounts.iter().find(|a| a.account_key == key)
    }

    pub fn offline_eligibility(&self) -> OfflineLaunchEligibility {
        evaluate_offline_launch_eligibility(self.active())
    }
}

pub fn resolve_ms_client_id() -> Result<String, AuthError> {
    resolve_ms_client_id_with_config(None)
}

/// Resolves the Microsoft Entra Public Client ID.
///
/// - In official release builds (`!cfg!(debug_assertions)`), ONLY the validated compile-time
///   embedded `OUTPOST_MS_CLIENT_ID` is trusted. Runtime environment variables and user config
///   cannot override or supply a Client ID.
/// - In debug/development builds, precedence is:
///   1. Valid user-configured `ms_client_id`
///   2. Valid runtime environment `OUTPOST_MS_CLIENT_ID`
///   3. Valid build-time compiled-in `OUTPOST_MS_CLIENT_ID`
///
/// Rejects empty values, known placeholders (`YOUR_MICROSOFT_CLIENT_ID`, etc.),
/// nil UUIDs, and non-UUID strings so invalid values never reach Microsoft.
pub fn resolve_ms_client_id_with_config(
    config_client_id: Option<&str>,
) -> Result<String, AuthError> {
    let runtime_outpost = std::env::var("OUTPOST_MS_CLIENT_ID").ok();
    resolve_ms_client_id_for_build(
        !cfg!(debug_assertions),
        config_client_id,
        runtime_outpost.as_deref(),
        None,
        option_env!("OUTPOST_MS_CLIENT_ID"),
    )
}

/// Deterministic helper resolving the Microsoft Entra Public Client ID for debug or release mode.
pub fn resolve_ms_client_id_for_build(
    is_release: bool,
    config_client_id: Option<&str>,
    runtime_outpost: Option<&str>,
    runtime_legacy: Option<&str>,
    compiled_outpost: Option<&str>,
) -> Result<String, AuthError> {
    if is_release {
        return compiled_outpost
            .ok_or(AuthError::NotConfigured)
            .and_then(validate_ms_client_id);
    }
    resolve_ms_client_id_with_sources(
        config_client_id,
        runtime_outpost,
        runtime_legacy,
        compiled_outpost,
    )
}

/// Deterministic helper resolving the Microsoft Entra Public Client ID from dev-mode sources.
pub fn resolve_ms_client_id_with_sources(
    config_client_id: Option<&str>,
    runtime_outpost: Option<&str>,
    runtime_legacy: Option<&str>,
    compiled_outpost: Option<&str>,
) -> Result<String, AuthError> {
    for candidate in [
        config_client_id,
        runtime_outpost,
        runtime_legacy,
        compiled_outpost,
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(valid) = validate_ms_client_id(candidate) {
            return Ok(valid);
        }
    }
    Err(AuthError::NotConfigured)
}

/// Progress stages for the native system-browser Microsoft OAuth2 + PKCE sign-in flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserAuthStage {
    OpeningBrowser,
    WaitingForCallback,
    CompletingVerification,
    RetrievingProfile,
}

impl BrowserAuthStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::OpeningBrowser => "Opening browser...",
            Self::WaitingForCallback => "Waiting for Microsoft authentication...",
            Self::CompletingVerification => "Completing account verification...",
            Self::RetrievingProfile => "Retrieving Minecraft profile...",
        }
    }
}

/// Runs the full native browser OAuth 2.0 Authorization Code + PKCE (S256) + OIDC nonce flow:
/// 1. Binds a temporary loopback-only HTTP listener on `127.0.0.1:0`.
/// 2. Generates isolated PKCE/state/nonce and opens the Microsoft authorization URL in the default browser.
/// 3. Waits for the single-use loopback callback (with timeout and cancellation).
/// 4. Exchanges the authorization code with PKCE + validates the OIDC nonce.
/// 5. Executes Xbox Live -> XSTS -> Minecraft Services -> entitlement -> profile -> Credential Manager.
pub async fn run_browser_auth_flow<F, S>(
    client_id: &str,
    open_browser: F,
    mut on_stage: S,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(String, AuthenticatedSession), AuthError>
where
    F: FnOnce(&str) -> bool,
    S: FnMut(BrowserAuthStage),
{
    let coord =
        AuthCoordinator::<ReqwestHttpClient, PlatformCredentialStore>::with_production_https(
            client_id,
        )?;

    on_stage(BrowserAuthStage::OpeningBrowser);
    let listener = LoopbackCallbackListener::bind().await?;
    let tx = BrowserAuthTransaction::new(client_id, listener.port())?;

    if !open_browser(&tx.authorize_url) {
        return Err(AuthError::Network(
            "Could not open your default system browser for Microsoft sign-in.".into(),
        ));
    }

    on_stage(BrowserAuthStage::WaitingForCallback);
    let callback = listener
        .wait_for_callback(&tx.state, DEFAULT_CALLBACK_TIMEOUT, cancel)
        .await?;

    on_stage(BrowserAuthStage::CompletingVerification);
    let ms_tokens = coord
        .exchange_authorization_code(
            &callback.code,
            &tx.redirect_uri,
            &tx.pkce.verifier,
            &tx.nonce,
            cancel,
        )
        .await?;

    on_stage(BrowserAuthStage::RetrievingProfile);
    let account_key = format!("outpost-{}", Uuid::new_v4());
    let session = coord
        .complete_minecraft_login(&account_key, &ms_tokens, cancel)
        .await?;

    Ok((account_key, session))
}

pub async fn start_device_code_flow(
    client_id: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<DeviceCodePrompt, AuthError> {
    let coord =
        AuthCoordinator::<ReqwestHttpClient, PlatformCredentialStore>::with_production_https(
            client_id,
        )?;
    coord.begin_device_auth(cancel).await
}

pub async fn finish_device_code_flow(
    client_id: &str,
    account_key: &str,
    prompt: &DeviceCodePrompt,
    cancel: &mut watch::Receiver<bool>,
) -> Result<AuthenticatedSession, AuthError> {
    let coord =
        AuthCoordinator::<ReqwestHttpClient, PlatformCredentialStore>::with_production_https(
            client_id,
        )?;
    let poll_interval = Duration::from_secs(prompt.interval_secs.max(1));
    let tokens = coord
        .poll_device_auth(prompt, poll_interval, cancel)
        .await?;
    coord
        .complete_minecraft_login(account_key, &tokens, cancel)
        .await
}

pub async fn refresh_or_load_session(
    client_id: &str,
    account_key: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Option<AuthenticatedSession>, AuthError> {
    let coord =
        AuthCoordinator::<ReqwestHttpClient, PlatformCredentialStore>::with_production_https(
            client_id,
        )?;
    coord
        .try_restore_or_refresh_session(account_key, Duration::from_secs(300), cancel)
        .await
}

pub fn delete_stored_credentials(account_key: &str) -> Result<(), AuthError> {
    let store = PlatformCredentialStore::new();
    store.delete(account_key)
}
