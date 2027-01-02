//! Authentication provider abstraction isolating Microsoft/Xbox/Minecraft Services
//! authentication from core offline-first launcher functionality.
//!
//! All Microsoft OAuth 2.0 + PKCE, OIDC RS256/JWKS verification, Xbox Live, XSTS,
//! Minecraft Services, and OS credential storage implementations remain preserved
//! in this crate and can be re-enabled without rewriting authentication logic.

use serde::{Deserialize, Serialize};

/// Supported authentication provider categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthProviderKind {
    /// Local/offline session backed only by previously authenticated and verified
    /// account metadata cached on disk. Never fabricates identities or bypasses ownership.
    OfflineCached,
    /// Official Microsoft OAuth 2.0 + PKCE -> Xbox Live -> XSTS -> Minecraft Services flow.
    Microsoft,
}

/// Availability status of an authentication provider in the current configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthProviderStatus {
    /// Provider is active and ready to handle authentication requests.
    Enabled,
    /// Provider is intentionally disabled by configuration (e.g. offline-first mode).
    DisabledByConfig,
    /// Provider is enabled, but required configuration (such as a valid Client ID) is absent.
    Unconfigured,
}

impl AuthProviderStatus {
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Enabled)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::DisabledByConfig => "Disabled (Offline-First Mode)",
            Self::Unconfigured => "Not Configured",
        }
    }
}

/// Centralized toggle controlling which authentication providers are active.
///
/// In the offline-first development phase, `microsoft_enabled` defaults to `false`.
/// It can be re-enabled in configuration or via `OUTPOST_ENABLE_MICROSOFT_AUTH=1`
/// without modifying or deleting any Microsoft authentication code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthProviderConfig {
    pub microsoft_enabled: bool,
    pub offline_first: bool,
}

impl Default for AuthProviderConfig {
    fn default() -> Self {
        Self {
            microsoft_enabled: false,
            offline_first: true,
        }
    }
}

impl AuthProviderConfig {
    /// Builds provider configuration with an explicit flag from launcher settings,
    /// optionally allowing `OUTPOST_ENABLE_MICROSOFT_AUTH=1` (or `true`) in development.
    pub fn from_setting(setting_enabled: bool) -> Self {
        let env_enabled = if cfg!(debug_assertions) {
            std::env::var("OUTPOST_ENABLE_MICROSOFT_AUTH")
                .ok()
                .is_some_and(|v| {
                    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
                })
        } else {
            false
        };
        Self {
            microsoft_enabled: setting_enabled || env_enabled,
            offline_first: true,
        }
    }

    /// Evaluates the effective status of the Microsoft authentication provider.
    /// Does not perform any network requests and never requires a Client ID when disabled.
    pub fn microsoft_status(&self, has_valid_client_id: bool) -> AuthProviderStatus {
        if !self.microsoft_enabled {
            AuthProviderStatus::DisabledByConfig
        } else if !has_valid_client_id {
            AuthProviderStatus::Unconfigured
        } else {
            AuthProviderStatus::Enabled
        }
    }

    /// Returns `true` if automatic background Microsoft auth/refresh calls are allowed.
    pub fn allows_automatic_microsoft_auth(&self, has_valid_client_id: bool) -> bool {
        self.microsoft_status(has_valid_client_id).is_enabled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_provider_disabled_by_default_without_requiring_client_id() {
        let cfg = AuthProviderConfig::default();
        assert!(!cfg.microsoft_enabled);
        assert!(cfg.offline_first);
        assert_eq!(
            cfg.microsoft_status(false),
            AuthProviderStatus::DisabledByConfig
        );
        assert_eq!(
            cfg.microsoft_status(true),
            AuthProviderStatus::DisabledByConfig
        );
        assert!(!cfg.allows_automatic_microsoft_auth(false));
        assert!(!cfg.allows_automatic_microsoft_auth(true));
    }

    #[test]
    fn microsoft_provider_can_be_reenabled_via_config() {
        let cfg = AuthProviderConfig {
            microsoft_enabled: true,
            offline_first: true,
        };
        assert_eq!(
            cfg.microsoft_status(false),
            AuthProviderStatus::Unconfigured
        );
        assert_eq!(cfg.microsoft_status(true), AuthProviderStatus::Enabled);
        assert!(!cfg.allows_automatic_microsoft_auth(false));
        assert!(cfg.allows_automatic_microsoft_auth(true));
    }
}
