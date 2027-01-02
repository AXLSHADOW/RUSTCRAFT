use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const OUTPOST_VERSION: &str = "0.1.0";
pub const PROTOCOL_VERSION: u32 = 1;
pub const PLUGIN_API_VERSION: u32 = 1;
pub const RCPACK_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum OutpostError {
    #[error("Invalid path: {0}")]
    InvalidPath(String),
    #[error("Authentication error: {0}")]
    Auth(String),
    #[error("Identity mismatch: {0}")]
    IdentityMismatch(String),
    #[error("Instance error: {0}")]
    Instance(String),
    #[error("Storage error: {0}")]
    Storage(String),
    #[error("Integrity check failed: expected {expected}, got {actual}")]
    IntegrityMismatch { expected: String, actual: String },
    #[error("Dependency conflict: {0}")]
    DependencyConflict(String),
    #[error("Not configured: {0}")]
    NotConfigured(String),
    #[error("Security violation: {0}")]
    SecurityViolation(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, OutpostError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountType {
    /// Local username-based account, no internet required, deterministic UUIDv5.
    Offline,
    /// Independent Outpost ecosystem account.
    NativeOutpost,
    /// Official Microsoft account (only enabled when authorized integration is configured).
    Microsoft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerAuthMode {
    SinglePlayer,
    LocalLan,
    OfflineUsernameOnly,
    OfflinePassword,
    OnlineOutpost,
    OnlineMicrosoft,
}

impl ServerAuthMode {
    pub fn requires_online_verification(self) -> bool {
        matches!(self, Self::OnlineOutpost | Self::OnlineMicrosoft)
    }

    pub fn impersonation_warning(self) -> Option<&'static str> {
        match self {
            Self::OfflineUsernameOnly => Some(
                "Username-only authentication does not verify player identity. Enable password, whitelist, or online authentication for untrusted players.",
            ),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    Stable,
    Beta,
    Alpha,
    Dev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModLoader {
    None,
    OutpostWasm,
    OutpostNative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPhase {
    ResolvingDependencies,
    PreparingFiles,
    Downloading,
    Verifying,
    Installing,
    Finalizing,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInfo {
    pub version: String,
    pub channel: ReleaseChannel,
    pub released_at: DateTime<Utc>,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerIdentity {
    pub uuid: Uuid,
    pub username: String,
    pub account_type: AccountType,
    pub verified: bool,
}
