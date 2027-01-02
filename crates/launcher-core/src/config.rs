//! Versioned persistent launcher settings and game profiles (Stage A.5.4).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::ThemeMode;

pub const LAUNCHER_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ConfigError {
    #[error("profile name cannot be empty or exceed 48 characters")]
    InvalidProfileName,
    #[error("a profile with that name already exists")]
    DuplicateProfileName,
    #[error("cannot delete the last remaining profile")]
    CannotDeleteLastProfile,
    #[error("profile not found: {0}")]
    ProfileNotFound(Uuid),
    #[error("unsafe or unsupported launch argument: {0}")]
    UnsafeLaunchArg(String),
    #[error("configuration I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LaunchMode {
    Online,
    #[default]
    Offline,
}

impl LaunchMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Offline => "Offline",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Online => {
                "Requires an authenticated Microsoft account with verified ownership for online-mode servers."
            }
            Self::Offline => {
                "Uses a legitimately cached verified profile only; does not grant online-mode multiplayer access."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Windowed,
    Borderless,
    Maximized,
}

/// Independent game profile with isolated save/world directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfileConfig {
    pub id: Uuid,
    pub name: String,
    pub world_id: String,
    pub extra_args: Vec<String>,
}

impl GameProfileConfig {
    pub fn default_profile() -> Self {
        Self {
            id: Uuid::from_u128(0x5255_5354_4352_4146_5400_0000_0000_0001),
            name: "Default".into(),
            world_id: "default".into(),
            extra_args: Vec::new(),
        }
    }
}

/// Versioned persistent launcher configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentLauncherConfig {
    pub config_version: u32,
    pub install_dir: Option<PathBuf>,
    pub window_mode: WindowMode,
    pub resolution: (u32, u32),
    pub close_launcher_on_exit: bool,
    pub diagnostic_logging: bool,
    pub theme: ThemeMode,
    pub active_profile_id: Uuid,
    pub profiles: Vec<GameProfileConfig>,
}

impl Default for PersistentLauncherConfig {
    fn default() -> Self {
        let def = GameProfileConfig::default_profile();
        Self {
            config_version: LAUNCHER_CONFIG_VERSION,
            install_dir: None,
            window_mode: WindowMode::Windowed,
            resolution: (1280, 720),
            close_launcher_on_exit: false,
            diagnostic_logging: true,
            theme: ThemeMode::Dark,
            active_profile_id: def.id,
            profiles: vec![def],
        }
    }
}

impl PersistentLauncherConfig {
    /// Loads configuration from `path`, safely recovering to defaults if missing,
    /// malformed, or from an unsupported version without deleting user data.
    pub fn load_or_default(path: &Path) -> (Self, Option<String>) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return (Self::default(), None);
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut cfg) if cfg.config_version == LAUNCHER_CONFIG_VERSION => {
                if cfg.profiles.is_empty() {
                    let def = GameProfileConfig::default_profile();
                    cfg.active_profile_id = def.id;
                    cfg.profiles.push(def);
                }
                if !cfg.profiles.iter().any(|p| p.id == cfg.active_profile_id) {
                    cfg.active_profile_id = cfg.profiles[0].id;
                }
                cfg.resolution.0 = cfg.resolution.0.clamp(640, 7680);
                cfg.resolution.1 = cfg.resolution.1.clamp(480, 4320);
                (cfg, None)
            }
            Ok(old) => (
                Self::default(),
                Some(format!(
                    "unsupported launcher config version {}; using defaults",
                    old.config_version
                )),
            ),
            Err(err) => (
                Self::default(),
                Some(format!("corrupt launcher config ({err}); using defaults")),
            ),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| ConfigError::Io(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut file =
                std::fs::File::create(&tmp).map_err(|e| ConfigError::Io(e.to_string()))?;
            file.write_all(json.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        std::fs::rename(&tmp, path).map_err(|e| ConfigError::Io(e.to_string()))?;
        Ok(())
    }

    pub fn active_profile(&self) -> &GameProfileConfig {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .unwrap_or(&self.profiles[0])
    }

    pub fn create_profile(
        &mut self,
        name: &str,
        world_id: &str,
    ) -> Result<GameProfileConfig, ConfigError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.len() > 48 {
            return Err(ConfigError::InvalidProfileName);
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(trimmed))
        {
            return Err(ConfigError::DuplicateProfileName);
        }
        let sanitized_world: String = world_id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let profile = GameProfileConfig {
            id: Uuid::new_v4(),
            name: trimmed.to_owned(),
            world_id: if sanitized_world.is_empty() {
                "default".into()
            } else {
                sanitized_world
            },
            extra_args: Vec::new(),
        };
        self.profiles.push(profile.clone());
        Ok(profile)
    }

    pub fn select_profile(&mut self, id: Uuid) -> Result<(), ConfigError> {
        if self.profiles.iter().any(|p| p.id == id) {
            self.active_profile_id = id;
            Ok(())
        } else {
            Err(ConfigError::ProfileNotFound(id))
        }
    }

    pub fn delete_profile(&mut self, id: Uuid) -> Result<(), ConfigError> {
        if self.profiles.len() <= 1 {
            return Err(ConfigError::CannotDeleteLastProfile);
        }
        let Some(pos) = self.profiles.iter().position(|p| p.id == id) else {
            return Err(ConfigError::ProfileNotFound(id));
        };
        self.profiles.remove(pos);
        if self.active_profile_id == id {
            self.active_profile_id = self.profiles[0].id;
        }
        Ok(())
    }

    /// Validates and builds the legacy argument list (retained for backward-compatible tests).
    pub fn build_launch_args(&self) -> Result<Vec<String>, ConfigError> {
        let profile = self.active_profile();
        let mut args = vec!["--world".to_owned(), profile.world_id.clone()];
        for arg in &profile.extra_args {
            if !is_allowed_launch_arg(arg) {
                return Err(ConfigError::UnsafeLaunchArg(arg.clone()));
            }
            args.push(arg.clone());
        }
        Ok(args)
    }
}

fn is_allowed_launch_arg(arg: &str) -> bool {
    matches!(arg, "--singleplayer")
}

pub const OUTPOST_CONFIG_VERSION: u32 = 2;

/// Official Minecraft: Java Edition installation profile managed by OUTPOST Launcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutpostInstallationConfig {
    pub id: Uuid,
    pub name: String,
    pub version_id: String,
    pub game_dir: Option<PathBuf>,
    pub java_exe: Option<PathBuf>,
    pub min_ram_mb: u32,
    pub max_ram_mb: u32,
    pub resolution: (u32, u32),
    pub jvm_args: Vec<String>,
    #[serde(default)]
    pub last_verified_unix: Option<i64>,
    #[serde(default)]
    pub last_launch_status: Option<String>,
}

impl OutpostInstallationConfig {
    pub fn default_installation(version_id: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "Latest Release".into(),
            version_id: version_id.into(),
            game_dir: None,
            java_exe: None,
            min_ram_mb: 1024,
            max_ram_mb: 4096,
            resolution: (1280, 720),
            jvm_args: Vec::new(),
            last_verified_unix: None,
            last_launch_status: None,
        }
    }
}

/// Persistent configuration for OUTPOST Launcher (`outpost_config.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutpostLauncherConfig {
    pub config_version: u32,
    pub minecraft_root_dir: Option<PathBuf>,
    pub window_mode: WindowMode,
    pub resolution: (u32, u32),
    pub close_launcher_on_exit: bool,
    pub diagnostic_logging: bool,
    pub theme: ThemeMode,
    pub show_snapshots: bool,
    pub download_concurrency: usize,
    pub check_updates_on_startup: bool,
    pub welcome_dismissed: bool,
    #[serde(default)]
    pub ms_client_id: Option<String>,
    #[serde(default)]
    pub microsoft_auth_enabled: bool,
    #[serde(default = "default_true")]
    pub offline_mode_preferred: bool,
    #[serde(default)]
    pub launch_mode: LaunchMode,
    #[serde(default = "default_true")]
    pub auto_java_selection: bool,
    #[serde(default)]
    pub theme_preset: Option<String>,
    #[serde(default = "default_true")]
    pub subtle_textures: bool,
    pub active_installation_id: Uuid,
    pub installations: Vec<OutpostInstallationConfig>,
}

fn default_true() -> bool {
    true
}

impl Default for OutpostLauncherConfig {
    fn default() -> Self {
        let def = OutpostInstallationConfig::default_installation("1.21.4");
        Self {
            config_version: OUTPOST_CONFIG_VERSION,
            minecraft_root_dir: None,
            window_mode: WindowMode::Windowed,
            resolution: (1280, 720),
            close_launcher_on_exit: false,
            diagnostic_logging: true,
            theme: ThemeMode::Dark,
            show_snapshots: false,
            download_concurrency: 4,
            check_updates_on_startup: true,
            welcome_dismissed: false,
            ms_client_id: None,
            microsoft_auth_enabled: false,
            offline_mode_preferred: true,
            launch_mode: LaunchMode::Offline,
            auto_java_selection: true,
            theme_preset: Some("outpost-dark".into()),
            subtle_textures: true,
            active_installation_id: def.id,
            installations: vec![def],
        }
    }
}

impl OutpostLauncherConfig {
    /// Loads `outpost_path`, or migrates from `legacy_path` (`launcher_config.json`) if present.
    pub fn load_or_migrate(
        outpost_path: &Path,
        legacy_path: Option<&Path>,
    ) -> (Self, Option<String>) {
        if let Ok(raw) = std::fs::read_to_string(outpost_path) {
            match serde_json::from_str::<Self>(&raw) {
                Ok(mut cfg) if cfg.config_version == OUTPOST_CONFIG_VERSION => {
                    cfg.sanitize();
                    return (cfg, None);
                }
                Ok(old) => {
                    return (
                        Self::default(),
                        Some(format!(
                            "Unsupported OUTPOST config version {}; using defaults",
                            old.config_version
                        )),
                    );
                }
                Err(err) => {
                    return (
                        Self::default(),
                        Some(format!("Corrupt OUTPOST config ({err}); using defaults")),
                    );
                }
            }
        }

        if let Some(leg_path) = legacy_path {
            if leg_path.is_file() {
                let backup_path = leg_path.with_extension("json.bak");
                if !backup_path.exists() {
                    if let Err(err) = std::fs::copy(leg_path, &backup_path) {
                        return (
                            Self::default(),
                            Some(format!(
                                "Failed to back up legacy launcher configuration ({err}); original file preserved"
                            )),
                        );
                    }
                }
                let (legacy, warn) = PersistentLauncherConfig::load_or_default(leg_path);
                let mut migrated = Self {
                    window_mode: legacy.window_mode,
                    resolution: legacy.resolution,
                    close_launcher_on_exit: legacy.close_launcher_on_exit,
                    diagnostic_logging: legacy.diagnostic_logging,
                    theme: legacy.theme,
                    ..Self::default()
                };
                if let Some(first) = migrated.installations.first_mut() {
                    first.resolution = legacy.resolution;
                }
                migrated.sanitize();
                let save_err = migrated.save(outpost_path).err();
                let msg = if let Some(err) = save_err {
                    format!("Migrated legacy configuration in memory, but failed to save OUTPOST config: {err}")
                } else {
                    warn.unwrap_or_else(|| {
                        "Migrated legacy launcher configuration to OUTPOST Launcher (legacy backup preserved)".into()
                    })
                };
                return (migrated, Some(msg));
            }
        }

        (Self::default(), None)
    }

    pub fn sanitize(&mut self) {
        if self.installations.is_empty() {
            let def = OutpostInstallationConfig::default_installation("1.21.4");
            self.active_installation_id = def.id;
            self.installations.push(def);
        }
        if !self
            .installations
            .iter()
            .any(|i| i.id == self.active_installation_id)
        {
            self.active_installation_id = self.installations[0].id;
        }
        self.resolution.0 = self.resolution.0.clamp(800, 7680);
        self.resolution.1 = self.resolution.1.clamp(540, 4320);
        self.download_concurrency = self.download_concurrency.clamp(1, 16);
        for inst in &mut self.installations {
            inst.min_ram_mb = inst.min_ram_mb.clamp(512, 32_768);
            inst.max_ram_mb = inst.max_ram_mb.clamp(inst.min_ram_mb, 65_536);
            inst.resolution.0 = inst.resolution.0.clamp(640, 7680);
            inst.resolution.1 = inst.resolution.1.clamp(480, 4320);
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| ConfigError::Io(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut file =
                std::fs::File::create(&tmp).map_err(|e| ConfigError::Io(e.to_string()))?;
            file.write_all(json.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| ConfigError::Io(e.to_string()))?;
        }
        std::fs::rename(&tmp, path).map_err(|e| ConfigError::Io(e.to_string()))?;
        Ok(())
    }

    pub fn active_installation(&self) -> &OutpostInstallationConfig {
        self.installations
            .iter()
            .find(|i| i.id == self.active_installation_id)
            .unwrap_or(&self.installations[0])
    }

    pub fn active_installation_mut(&mut self) -> &mut OutpostInstallationConfig {
        let id = self.active_installation_id;
        if let Some(idx) = self.installations.iter().position(|i| i.id == id) {
            &mut self.installations[idx]
        } else {
            &mut self.installations[0]
        }
    }
}
