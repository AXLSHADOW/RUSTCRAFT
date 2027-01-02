//! Official Minecraft: Java Edition JVM launch command builder with secret redaction.

use std::collections::HashSet;
use std::path::PathBuf;

use thiserror::Error;
use uuid::Uuid;

use crate::java_runtime::{validate_java_compatibility, JavaRuntimeError, JavaRuntimeInfo};
use crate::minecraft::{
    current_os_arch, current_os_name, evaluate_rules, ArgValue, ArgumentEntry, VersionMetadata,
};
use crate::mojang_download::InstalledVersionPaths;

pub const MIN_VALID_RAM_MB: u32 = 512;
pub const MAX_VALID_RAM_MB: u32 = 65_536;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LaunchBuildError {
    #[error("Java runtime error: {0}")]
    Java(#[from] JavaRuntimeError),
    #[error("missing client JAR: {0}")]
    MissingClientJar(PathBuf),
    #[error("missing library JAR: {0}")]
    MissingLibrary(PathBuf),
    #[error("invalid RAM range: min={min_mb}MB, max={max_mb}MB")]
    InvalidRam { min_mb: u32, max_mb: u32 },
    #[error("unsafe JVM argument rejected: {0}")]
    UnsafeJvmArg(String),
    #[error("authentication required before launching Minecraft")]
    MissingAuthentication,
}

/// Explicitly separated launch identity adapter feeding the shared Minecraft JVM launch pipeline.
///
/// Guarantees that Microsoft account credentials, verified cached-owner offline sessions,
/// and development-only username offline profiles never silently fall back or reuse tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchIdentity {
    /// Authenticated Microsoft account with a live Minecraft Services access token.
    MicrosoftAccount {
        username: String,
        uuid: Uuid,
        access_token: String,
        client_id: String,
    },
    /// Previously authenticated Microsoft account with verified ownership running offline.
    /// Deliberately carries NO access token.
    VerifiedCachedOffline { username: String, uuid: Uuid },
    /// Development-only local username profile (enabled strictly via `dev-offline-profiles`).
    /// Never claims Microsoft ownership or online-mode access.
    #[cfg(feature = "dev-offline-profiles")]
    DevOfflineProfile { username: String, uuid: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchIdentityArgs {
    pub username: String,
    pub uuid: Uuid,
    pub access_token: String,
    pub user_type: String,
    pub client_id: String,
}

impl LaunchIdentity {
    /// Converts the selected identity into validated launch arguments for the shared pipeline.
    pub fn into_args(self) -> Result<LaunchIdentityArgs, LaunchBuildError> {
        match self {
            Self::MicrosoftAccount {
                username,
                uuid,
                access_token,
                client_id,
            } => {
                if username.trim().is_empty() || access_token.trim().is_empty() {
                    return Err(LaunchBuildError::MissingAuthentication);
                }
                Ok(LaunchIdentityArgs {
                    username,
                    uuid,
                    access_token,
                    user_type: "msa".to_owned(),
                    client_id,
                })
            }
            Self::VerifiedCachedOffline { username, uuid } => {
                if username.trim().is_empty() {
                    return Err(LaunchBuildError::MissingAuthentication);
                }
                Ok(LaunchIdentityArgs {
                    username,
                    uuid,
                    access_token: "0".to_owned(),
                    user_type: "msa".to_owned(),
                    client_id: "0".to_owned(),
                })
            }
            #[cfg(feature = "dev-offline-profiles")]
            Self::DevOfflineProfile { username, uuid } => {
                if username.trim().is_empty() {
                    return Err(LaunchBuildError::MissingAuthentication);
                }
                Ok(LaunchIdentityArgs {
                    username,
                    uuid,
                    access_token: "0".to_owned(),
                    user_type: "legacy".to_owned(),
                    client_id: "0".to_owned(),
                })
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct LaunchContext<'a> {
    pub meta: &'a VersionMetadata,
    pub paths: &'a InstalledVersionPaths,
    pub java: &'a JavaRuntimeInfo,
    pub game_dir: PathBuf,
    pub min_ram_mb: u32,
    pub max_ram_mb: u32,
    pub resolution: Option<(u32, u32)>,
    pub extra_jvm_args: Vec<String>,
    pub username: String,
    pub uuid: Uuid,
    pub access_token: String,
    pub user_type: String,
    pub client_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltLaunchCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Safe copy of `args` with `access_token` redacted for logs and diagnostics.
    pub redacted_args: Vec<String>,
}

pub fn validate_ram_bounds(min_mb: u32, max_mb: u32) -> Result<(), LaunchBuildError> {
    if min_mb < MIN_VALID_RAM_MB || max_mb > MAX_VALID_RAM_MB || min_mb > max_mb {
        return Err(LaunchBuildError::InvalidRam { min_mb, max_mb });
    }
    Ok(())
}

pub fn validate_user_jvm_args(args: &[String]) -> Result<(), LaunchBuildError> {
    for arg in args {
        let trimmed = arg.trim();
        if trimmed.is_empty()
            || trimmed.contains('\n')
            || trimmed.contains('\r')
            || trimmed.contains('\0')
            || trimmed.contains('&')
            || trimmed.contains('|')
            || trimmed.contains(';')
            || trimmed.contains('`')
        {
            return Err(LaunchBuildError::UnsafeJvmArg(arg.clone()));
        }
        if !trimmed.starts_with('-')
            || trimmed == "-cp"
            || trimmed == "-classpath"
            || trimmed.starts_with("-Xms")
            || trimmed.starts_with("-Xmx")
            || trimmed.starts_with("-Djava.library.path=")
        {
            return Err(LaunchBuildError::UnsafeJvmArg(arg.clone()));
        }
    }
    Ok(())
}

pub fn build_minecraft_jvm_command(
    ctx: &LaunchContext<'_>,
) -> Result<BuiltLaunchCommand, LaunchBuildError> {
    validate_java_compatibility(ctx.java, ctx.meta.required_java_major())?;
    validate_ram_bounds(ctx.min_ram_mb, ctx.max_ram_mb)?;
    validate_user_jvm_args(&ctx.extra_jvm_args)?;
    if ctx.username.trim().is_empty() || ctx.access_token.trim().is_empty() {
        return Err(LaunchBuildError::MissingAuthentication);
    }
    if !ctx.paths.client_jar.is_file() {
        return Err(LaunchBuildError::MissingClientJar(
            ctx.paths.client_jar.clone(),
        ));
    }
    for lib in &ctx.paths.classpath {
        if !lib.is_file() {
            return Err(LaunchBuildError::MissingLibrary(lib.clone()));
        }
    }

    let cp_sep = if cfg!(windows) { ";" } else { ":" };
    let classpath_str = ctx
        .paths
        .classpath
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(cp_sep);

    let os_name = current_os_name();
    let os_arch = current_os_arch();
    let mut features = HashSet::new();
    if ctx.resolution.is_some() {
        features.insert("has_custom_resolution");
    }

    let substitute = |s: &str, redact: bool| -> String {
        let token = if redact {
            "[REDACTED]"
        } else {
            &ctx.access_token
        };
        let (rw, rh) = ctx.resolution.unwrap_or((1280, 720));
        s.replace("${auth_player_name}", &ctx.username)
            .replace("${version_name}", &ctx.meta.id)
            .replace("${game_directory}", &ctx.game_dir.to_string_lossy())
            .replace("${assets_root}", &ctx.paths.assets_dir.to_string_lossy())
            .replace("${assets_index_name}", &ctx.meta.assets)
            .replace("${auth_uuid}", &ctx.uuid.simple().to_string())
            .replace("${auth_access_token}", token)
            .replace("${clientid}", &ctx.client_id)
            .replace("${auth_xuid}", if redact { "[REDACTED]" } else { "0" })
            .replace("${user_type}", &ctx.user_type)
            .replace("${version_type}", "release")
            .replace(
                "${natives_directory}",
                &ctx.paths.natives_dir.to_string_lossy(),
            )
            .replace("${launcher_name}", "OUTPOST")
            .replace("${launcher_version}", "1.0")
            .replace("${classpath}", &classpath_str)
            .replace("${resolution_width}", &rw.to_string())
            .replace("${resolution_height}", &rh.to_string())
    };

    let mut args = Vec::new();
    let mut redacted_args = Vec::new();

    args.push(format!("-Xms{}M", ctx.min_ram_mb));
    redacted_args.push(format!("-Xms{}M", ctx.min_ram_mb));
    args.push(format!("-Xmx{}M", ctx.max_ram_mb));
    redacted_args.push(format!("-Xmx{}M", ctx.max_ram_mb));

    for extra in &ctx.extra_jvm_args {
        let t = extra.trim().to_owned();
        args.push(t.clone());
        redacted_args.push(t);
    }

    if let Some(ref arg_section) = ctx.meta.arguments {
        for entry in &arg_section.jvm {
            append_arg_entry(
                entry,
                os_name,
                os_arch,
                &features,
                &substitute,
                &mut args,
                &mut redacted_args,
            );
        }
    } else {
        let nat = format!("-Djava.library.path={}", ctx.paths.natives_dir.display());
        args.push(nat.clone());
        redacted_args.push(nat);
        args.push("-cp".into());
        redacted_args.push("-cp".into());
        args.push(classpath_str.clone());
        redacted_args.push(classpath_str.clone());
    }

    args.push(ctx.meta.main_class.clone());
    redacted_args.push(ctx.meta.main_class.clone());

    if let Some(ref arg_section) = ctx.meta.arguments {
        for entry in &arg_section.game {
            append_arg_entry(
                entry,
                os_name,
                os_arch,
                &features,
                &substitute,
                &mut args,
                &mut redacted_args,
            );
        }
    } else if let Some(ref legacy) = ctx.meta.minecraft_arguments {
        for part in legacy.split_whitespace() {
            args.push(substitute(part, false));
            redacted_args.push(substitute(part, true));
        }
    }

    Ok(BuiltLaunchCommand {
        program: ctx.java.path.clone(),
        args,
        redacted_args,
    })
}

fn append_arg_entry<F>(
    entry: &ArgumentEntry,
    os_name: &str,
    os_arch: &str,
    features: &HashSet<&str>,
    substitute: &F,
    args: &mut Vec<String>,
    redacted_args: &mut Vec<String>,
) where
    F: Fn(&str, bool) -> String,
{
    match entry {
        ArgumentEntry::Literal(s) => {
            args.push(substitute(s, false));
            redacted_args.push(substitute(s, true));
        }
        ArgumentEntry::Conditional { rules, value } => {
            if !evaluate_rules(Some(rules), os_name, os_arch, features) {
                return;
            }
            match value {
                ArgValue::Single(s) => {
                    args.push(substitute(s, false));
                    redacted_args.push(substitute(s, true));
                }
                ArgValue::Multiple(list) => {
                    for s in list {
                        args.push(substitute(s, false));
                        redacted_args.push(substitute(s, true));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_identity_adapter_isolates_microsoft_and_offline_modes() {
        let uid = Uuid::new_v4();

        let ms = LaunchIdentity::MicrosoftAccount {
            username: "VerifiedPlayer".into(),
            uuid: uid,
            access_token: "tok_example".into(),
            client_id: "cid_example".into(),
        }
        .into_args()
        .expect("valid microsoft identity");
        assert_eq!(ms.user_type, "msa");
        assert_eq!(ms.access_token, "tok_example");
        assert_eq!(ms.client_id, "cid_example");

        let empty_tok = LaunchIdentity::MicrosoftAccount {
            username: "VerifiedPlayer".into(),
            uuid: uid,
            access_token: "   ".into(),
            client_id: "cid_example".into(),
        }
        .into_args();
        assert_eq!(empty_tok, Err(LaunchBuildError::MissingAuthentication));

        let cached = LaunchIdentity::VerifiedCachedOffline {
            username: "VerifiedPlayer".into(),
            uuid: uid,
        }
        .into_args()
        .expect("valid cached offline identity");
        assert_eq!(cached.access_token, "0");
        assert_eq!(cached.user_type, "msa");
        assert_eq!(cached.client_id, "0");
    }

    #[test]
    #[cfg(feature = "dev-offline-profiles")]
    fn dev_offline_identity_uses_legacy_type_and_zero_token() {
        let uid = Uuid::new_v4();
        let dev = LaunchIdentity::DevOfflineProfile {
            username: "LocalDev".into(),
            uuid: uid,
        }
        .into_args()
        .expect("valid dev offline identity");
        assert_eq!(dev.access_token, "0");
        assert_eq!(dev.user_type, "legacy");
        assert_eq!(dev.client_id, "0");
    }
}
