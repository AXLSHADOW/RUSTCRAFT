use outpost_shared::{OutpostError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Safely join a base directory with an untrusted relative path.
/// Rejects path traversal (`..`), absolute paths, root dirs, and drive prefixes.
pub fn safe_join(base: &Path, relative: &str) -> Result<PathBuf> {
    if relative.is_empty() || relative.contains('\0') {
        return Err(OutpostError::InvalidPath("empty or null path".into()));
    }
    let rel_path = Path::new(relative);
    let mut normalized = PathBuf::new();

    for component in rel_path.components() {
        match component {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if is_windows_reserved_name(&s) {
                    return Err(OutpostError::InvalidPath(format!(
                        "reserved device name: {s}"
                    )));
                }
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(OutpostError::InvalidPath(format!(
                    "disallowed path component in: {relative}"
                )));
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(OutpostError::InvalidPath(
            "path resolves to base directory".into(),
        ));
    }

    Ok(base.join(normalized))
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub os: String,
    pub arch: String,
    pub logical_cpus: usize,
    pub recommended_render_distance: u8,
    pub recommended_simulation_distance: u8,
}

impl HardwareProfile {
    pub fn detect() -> Self {
        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let (render, sim) = if logical_cpus >= 12 {
            (16, 10)
        } else if logical_cpus >= 6 {
            (12, 8)
        } else {
            (8, 6)
        };
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            logical_cpus,
            recommended_render_distance: render,
            recommended_simulation_distance: sim,
        }
    }
}

pub fn init_logging(default_filter: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_allows_normal_relative_paths() {
        let base = Path::new("/data/instances");
        let joined = safe_join(base, "survival/config/game.json").unwrap();
        assert_eq!(joined, base.join("survival/config/game.json"));
    }

    #[test]
    fn safe_join_rejects_traversal_and_reserved() {
        let base = Path::new("/data/instances");
        assert!(safe_join(base, "../secrets").is_err());
        assert!(safe_join(base, "foo/../../bar").is_err());
        assert!(safe_join(base, "CON.txt").is_err());
        assert!(safe_join(base, "/etc/passwd").is_err());
    }
}
