use chrono::{DateTime, Utc};
use outpost_shared::{OutpostError, ReleaseChannel, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub channel: ReleaseChannel,
    pub released_at: DateTime<Utc>,
    pub download_url: String,
    pub sha256: String,
    pub signature_ed25519: Option<String>,
    pub notes: String,
}

impl UpdateManifest {
    pub fn ensure_signed(&self) -> Result<()> {
        if self
            .signature_ed25519
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            return Err(OutpostError::SecurityViolation(
                "Update manifest is missing an Ed25519 signature.".into(),
            ));
        }
        Ok(())
    }
}
