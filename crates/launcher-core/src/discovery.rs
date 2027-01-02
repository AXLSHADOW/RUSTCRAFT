//! Legacy installation discovery and executable validation (Stage A.5.4).
//!
//! Note: Retained strictly for backward compatibility with existing process-lifecycle
//! integration tests (`tests/launcher_integration.rs`). Official Minecraft: Java Edition
//! installation discovery and launching are handled by `mojang_download.rs` and `launch_cmd.rs`.

use std::path::{Path, PathBuf};

use outpost_shared::OUTPOST_VERSION;
use thiserror::Error;

/// Expected client executable filename on the current platform.
#[cfg(windows)]
pub const CLIENT_EXE_NAME: &str = "outpost-client.exe";
#[cfg(not(windows))]
pub const CLIENT_EXE_NAME: &str = "outpost-client";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum InstallValidationError {
    #[error("installation directory does not exist: {0}")]
    MissingDirectory(PathBuf),
    #[error("client executable not found: {0}")]
    MissingExecutable(PathBuf),
    #[error("client executable path is not a regular file: {0}")]
    NotAFile(PathBuf),
    #[error("invalid installation path: {0}")]
    InvalidPath(String),
    #[error("failed to inspect installation path: {0}")]
    Io(String),
}

/// Validated OUTPOST client installation layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredInstallation {
    pub root_dir: PathBuf,
    pub client_exe: PathBuf,
    pub config_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub worlds_dir: PathBuf,
    pub version: String,
}

/// Discovers and validates the `outpost-client` installation.
///
/// Search order:
/// 1. Explicit `configured_root` (if `Some`) — fails closed if invalid.
/// 2. Directory containing `current_exe` (packaged Windows release layout).
/// 3. `./outpost-client(.exe)` in current working directory.
pub fn discover_installation(
    configured_root: Option<&Path>,
    current_exe: Option<&Path>,
) -> Result<DiscoveredInstallation, InstallValidationError> {
    if let Some(root) = configured_root {
        return validate_installation_dir(root);
    }

    if let Some(exe) = current_exe {
        if let Some(dir) = exe.parent() {
            if let Ok(found) = validate_installation_dir(dir) {
                return Ok(found);
            }
        }
    }

    let cwd = std::env::current_dir().map_err(|e| InstallValidationError::Io(e.to_string()))?;
    for candidate in [
        cwd.clone(),
        cwd.join("target").join("release"),
        cwd.join("target").join("debug"),
    ] {
        if let Ok(found) = validate_installation_dir(&candidate) {
            return Ok(found);
        }
    }

    Err(InstallValidationError::MissingExecutable(
        cwd.join(CLIENT_EXE_NAME),
    ))
}

/// Validates a specific directory contains a valid `outpost-client` executable.
pub fn validate_installation_dir(
    root: &Path,
) -> Result<DiscoveredInstallation, InstallValidationError> {
    if root.as_os_str().is_empty() {
        return Err(InstallValidationError::InvalidPath(
            "installation directory cannot be empty".into(),
        ));
    }
    if !root.exists() {
        return Err(InstallValidationError::MissingDirectory(root.to_path_buf()));
    }
    let canonical_root =
        std::fs::canonicalize(root).map_err(|e| InstallValidationError::Io(e.to_string()))?;
    let exe_path = canonical_root.join(CLIENT_EXE_NAME);
    if !exe_path.exists() {
        return Err(InstallValidationError::MissingExecutable(exe_path));
    }
    let meta =
        std::fs::metadata(&exe_path).map_err(|e| InstallValidationError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(InstallValidationError::NotAFile(exe_path));
    }
    let canonical_exe =
        std::fs::canonicalize(&exe_path).map_err(|e| InstallValidationError::Io(e.to_string()))?;

    Ok(DiscoveredInstallation {
        config_dir: canonical_root.join("config"),
        logs_dir: canonical_root.join("logs"),
        worlds_dir: canonical_root.join("worlds"),
        root_dir: canonical_root,
        client_exe: canonical_exe,
        version: OUTPOST_VERSION.to_owned(),
    })
}
