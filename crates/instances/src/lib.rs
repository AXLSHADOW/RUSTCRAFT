use chrono::{DateTime, Utc};
use outpost_shared::{GameMode, ModLoader, OutpostError, Result, RCPACK_SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphicsProfile {
    pub render_distance: u8,
    pub simulation_distance: u8,
    pub fps_limit: u16,
    pub vsync: bool,
    pub fullscreen: bool,
    pub width: u32,
    pub height: u32,
}

impl Default for GraphicsProfile {
    fn default() -> Self {
        Self {
            render_distance: 12,
            simulation_distance: 8,
            fps_limit: 120,
            vsync: true,
            fullscreen: false,
            width: 1280,
            height: 720,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceConfig {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub game_version: String,
    pub loader: ModLoader,
    pub default_game_mode: GameMode,
    pub pinned: bool,
    pub hidden: bool,
    pub icon: String,
    pub graphics: GraphicsProfile,
    pub game_args: Vec<String>,
    /// Per-instance environment overrides; launcher secrets are never inherited.
    pub env_vars: BTreeMap<String, String>,
    pub created_at: DateTime<Utc>,
    pub last_played: Option<DateTime<Utc>>,
}

impl InstanceConfig {
    pub fn new(
        name: impl Into<String>,
        game_version: impl Into<String>,
        loader: ModLoader,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            game_version: game_version.into(),
            loader,
            default_game_mode: GameMode::Survival,
            pinned: false,
            hidden: false,
            icon: "cube".into(),
            graphics: GraphicsProfile::default(),
            game_args: Vec::new(),
            env_vars: BTreeMap::new(),
            created_at: Utc::now(),
            last_played: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicationOptions {
    pub copy_mods: bool,
    pub copy_worlds: bool,
    pub copy_resource_packs: bool,
    pub copy_configs: bool,
    pub copy_screenshots: bool,
    pub copy_player_settings: bool,
    pub copy_runtime_config: bool,
}

impl Default for DuplicationOptions {
    fn default() -> Self {
        Self {
            copy_mods: true,
            copy_worlds: false,
            copy_resource_packs: true,
            copy_configs: true,
            copy_screenshots: false,
            copy_player_settings: true,
            copy_runtime_config: true,
        }
    }
}

/// Manifest embedded in `.rcpack` archives.
/// Credentials, tokens, and account metadata are strictly forbidden.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RcPackManifest {
    pub schema_version: u32,
    pub name: String,
    pub game_version: String,
    pub loader: ModLoader,
    pub includes_worlds: bool,
    pub file_hashes: BTreeMap<String, String>,
    pub missing_dependencies: Vec<String>,
}

impl RcPackManifest {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != RCPACK_SCHEMA_VERSION {
            return Err(OutpostError::Instance(format!(
                "unsupported .rcpack schema version: {}",
                self.schema_version
            )));
        }
        for path in self.file_hashes.keys() {
            let lower = path.to_ascii_lowercase();
            if lower.contains("accounts.json")
                || lower.contains("token")
                || lower.contains("secret")
            {
                return Err(OutpostError::SecurityViolation(format!(
                    ".rcpack must never include credential file: {path}"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rcpack_rejects_credential_files() {
        let mut hashes = BTreeMap::new();
        hashes.insert("accounts.json".into(), "deadbeef".into());
        let manifest = RcPackManifest {
            schema_version: RCPACK_SCHEMA_VERSION,
            name: "Bad Pack".into(),
            game_version: "0.1.0".into(),
            loader: ModLoader::None,
            includes_worlds: false,
            file_hashes: hashes,
            missing_dependencies: vec![],
        };
        assert!(manifest.validate().is_err());
    }
}
