pub mod auth_coordinator;
pub mod credential_storage;
pub mod http_client;
pub mod microsoft_device;
pub mod microsoft_oauth;
pub mod oidc;
pub mod provider;
pub mod reqwest_client;
#[cfg(windows)]
pub mod windows_credman;
pub mod xbox_services;

pub use provider::{AuthProviderConfig, AuthProviderKind, AuthProviderStatus};

use chrono::{DateTime, Utc};
use outpost_shared::{AccountType, OutpostError, PlayerIdentity, Result, ServerAuthMode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Dedicated namespace for offline player UUIDv5 derivation so offline identities
/// are deterministic per username yet strictly separated from online identities.
pub const OFFLINE_UUID_NAMESPACE: Uuid = Uuid::from_bytes([
    0x72, 0x75, 0x73, 0x74, 0x63, 0x72, 0x61, 0x66, 0x74, 0x2d, 0x6f, 0x66, 0x66, 0x6c, 0x69, 0x6e,
]);

/// Derives a stable, deterministic UUID for an offline account username.
pub fn offline_uuid_for_username(username: &str) -> Uuid {
    let normalized = format!("offline:{}", username.trim().to_ascii_lowercase());
    Uuid::new_v5(&OFFLINE_UUID_NAMESPACE, normalized.as_bytes())
}

pub fn validate_username(username: &str) -> Result<String> {
    let trimmed = username.trim();
    if trimmed.len() < 3 || trimmed.len() > 24 {
        return Err(OutpostError::Auth(
            "Username must be between 3 and 24 characters.".into(),
        ));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(OutpostError::Auth(
            "Username may only contain letters, numbers, '_' and '-'.".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Non-secret account metadata stored in `accounts.json`.
/// Tokens and credentials are NEVER stored in this struct; they live in the OS keyring.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedAccount {
    pub uuid: Uuid,
    pub username: String,
    pub account_type: AccountType,
    pub is_default: bool,
    pub avatar_color: String,
    pub created_at: DateTime<Utc>,
    pub last_used: DateTime<Utc>,
    pub session_verified: bool,
}

impl SavedAccount {
    pub fn new_offline(username: &str) -> Result<Self> {
        let valid = validate_username(username)?;
        let now = Utc::now();
        Ok(Self {
            uuid: offline_uuid_for_username(&valid),
            username: valid,
            account_type: AccountType::Offline,
            is_default: false,
            avatar_color: "#6366f1".into(),
            created_at: now,
            last_used: now,
            session_verified: false,
        })
    }

    pub fn identity(&self) -> PlayerIdentity {
        PlayerIdentity {
            uuid: self.uuid,
            username: self.username.clone(),
            account_type: self.account_type,
            verified: self.session_verified,
        }
    }
}

/// Verifies that an account is permitted to join a server configured with `mode`.
/// Offline identities are ALWAYS rejected on verified online servers.
pub fn check_server_auth_compatibility(account: &SavedAccount, mode: ServerAuthMode) -> Result<()> {
    match mode {
        ServerAuthMode::SinglePlayer
        | ServerAuthMode::LocalLan
        | ServerAuthMode::OfflineUsernameOnly
        | ServerAuthMode::OfflinePassword => Ok(()),
        ServerAuthMode::OnlineOutpost => {
            if account.account_type == AccountType::NativeOutpost && account.session_verified {
                Ok(())
            } else {
                Err(OutpostError::IdentityMismatch(
                    "This server requires a verified native Outpost account.".into(),
                ))
            }
        }
        ServerAuthMode::OnlineMicrosoft => {
            if account.account_type == AccountType::Microsoft && account.session_verified {
                Ok(())
            } else {
                Err(OutpostError::IdentityMismatch(
                    "This server requires a verified Microsoft account.".into(),
                ))
            }
        }
    }
}

/// Official Microsoft OAuth2 + PKCE configuration status.
/// Never simulates authentication when unconfigured.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrosoftAuthConfig {
    pub client_id: Option<String>,
}

impl MicrosoftAuthConfig {
    pub fn from_env() -> Self {
        let compiled = option_env!("OUTPOST_MS_CLIENT_ID")
            .and_then(|s| microsoft_oauth::validate_ms_client_id(s).ok());
        let client_id = if cfg!(debug_assertions) {
            compiled.or_else(|| {
                std::env::var("OUTPOST_MS_CLIENT_ID")
                    .ok()
                    .and_then(|s| microsoft_oauth::validate_ms_client_id(&s).ok())
            })
        } else {
            compiled
        };
        Self { client_id }
    }

    pub fn is_configured(&self) -> bool {
        self.client_id.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_is_deterministic_and_case_insensitive() {
        let a = offline_uuid_for_username("Shadow");
        let b = offline_uuid_for_username("shadow");
        assert_eq!(a, b);
    }

    #[test]
    fn offline_account_cannot_join_online_server() {
        let offline = SavedAccount::new_offline("Builder").unwrap();
        assert!(check_server_auth_compatibility(&offline, ServerAuthMode::OnlineOutpost).is_err());
        assert!(
            check_server_auth_compatibility(&offline, ServerAuthMode::OnlineMicrosoft).is_err()
        );
        assert!(check_server_auth_compatibility(&offline, ServerAuthMode::SinglePlayer).is_ok());
    }
}
