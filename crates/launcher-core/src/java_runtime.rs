//! Java runtime detection, version/vendor/arch parsing, compatibility matching,
//! and official Eclipse Temurin (Adoptium) managed runtime downloads.

use std::collections::HashSet;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flate2::bufread::DeflateDecoder;
use flate2::Crc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::minecraft::validate_safe_relative_path;

pub const ADOPTIUM_API_BASE: &str = "https://api.adoptium.net/v3/assets/latest";

/// Supported Java major versions relevant to Minecraft versions (LTS + feature releases).
pub const JAVA_SUPPORTED_MAJORS: &[u32] = &[8, 11, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25];

/// Trusted Java distribution metadata. Only Eclipse Temurin uses automated in-app
/// Adoptium API v3 downloads; other distributions are detected when installed locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JavaDistribution {
    EclipseTemurin,
    MicrosoftOpenJdk,
    AmazonCorretto,
    AzulZulu,
}

impl JavaDistribution {
    pub fn label(self) -> &'static str {
        match self {
            Self::EclipseTemurin => "Eclipse Temurin",
            Self::MicrosoftOpenJdk => "Microsoft OpenJDK",
            Self::AmazonCorretto => "Amazon Corretto",
            Self::AzulZulu => "Azul Zulu",
        }
    }

    pub fn supports_managed_download(self) -> bool {
        matches!(self, Self::EclipseTemurin)
    }
}

/// Entry in OUTPOST's Java version catalogue with Minecraft compatibility guidance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaCatalogueEntry {
    pub major_version: u32,
    pub is_lts: bool,
    pub distribution: JavaDistribution,
    pub recommended_for: &'static str,
    pub installed: bool,
    /// `true` when Adoptium API v3 publishes official long-term GA releases for this major.
    pub managed_download_supported: bool,
}

/// Returns the Java runtime catalogue enriched with local installation status.
pub fn build_java_catalogue(installed: &[JavaRuntimeInfo]) -> Vec<JavaCatalogueEntry> {
    JAVA_SUPPORTED_MAJORS
        .iter()
        .map(|&major| {
            let is_lts = matches!(major, 8 | 11 | 17 | 21 | 25);
            let recommended_for = match major {
                8 => "Minecraft 1.16.5 and older",
                11 => "Legacy modded / tooling",
                16 => "Minecraft 1.17 – 1.17.1 (system/manual install)",
                17 => "Minecraft 1.18 – 1.20.4",
                21 => "Minecraft 1.20.5+ (current standard)",
                25 => "Future / experimental releases",
                _ => "Optional / custom compatibility",
            };
            JavaCatalogueEntry {
                major_version: major,
                is_lts,
                distribution: JavaDistribution::EclipseTemurin,
                recommended_for,
                installed: installed.iter().any(|r| r.major_version == major),
                managed_download_supported: is_lts,
            }
        })
        .collect()
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum JavaRuntimeError {
    #[error("Java executable does not exist or is not a file: {0}")]
    MissingExecutable(PathBuf),
    #[error("failed to execute Java version probe: {0}")]
    ProbeFailed(String),
    #[error("could not parse Java version output")]
    UnparseableVersion,
    #[error(
        "incompatible Java runtime: found Java {found}, but Minecraft requires Java {required}+"
    )]
    IncompatibleVersion { found: u32, required: u32 },
    #[error("Java download failed: {0}")]
    DownloadFailed(String),
    #[error("Java checksum verification failed: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("Java archive extraction failed: {0}")]
    ExtractFailed(String),
    #[error("cannot remove unmanaged system Java runtime: {0}")]
    NotManagedRuntime(PathBuf),
    #[error("Java download cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaRuntimeInfo {
    pub path: PathBuf,
    pub major_version: u32,
    pub raw_version: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub managed_by_outpost: bool,
}

#[derive(Debug, Clone)]
pub struct JavaDownloadProgress {
    pub stage: String,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
}

/// Parses `java -version` output (handles `1.8.0_x` -> `8`, `17.0.10` -> `17`, `21.0.5` -> `21`).
pub fn parse_java_version_output(output: &str) -> Option<u32> {
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("version") {
            continue;
        }
        let start = line.find('"')? + 1;
        let rest = &line[start..];
        let end = rest.find('"')?;
        let ver = &rest[..end];
        return parse_semver_major(ver);
    }
    None
}

fn parse_semver_major(ver: &str) -> Option<u32> {
    let trimmed = ver.trim();
    let mut parts = trimmed.split(['.', '-', '_', '+']);
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn read_release_metadata(java_exe: &Path) -> (String, String) {
    let mut vendor = String::new();
    let mut arch = String::new();
    if let Some(home) = java_exe.parent().and_then(|b| b.parent()) {
        if let Ok(raw) = std::fs::read_to_string(home.join("release")) {
            for line in raw.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    let val = v.trim().trim_matches('"');
                    match k.trim() {
                        "IMPLEMENTOR" => vendor = val.to_owned(),
                        "OS_ARCH" => arch = val.to_owned(),
                        _ => {}
                    }
                }
            }
        }
    }
    if vendor.is_empty() {
        let p = java_exe.to_string_lossy().to_ascii_lowercase();
        if p.contains("adoptium") || p.contains("temurin") {
            vendor = "Eclipse Adoptium".into();
        } else if p.contains("microsoft") {
            vendor = "Microsoft".into();
        } else if p.contains("zulu") {
            vendor = "Azul Zulu".into();
        } else if p.contains("bellsoft") {
            vendor = "BellSoft Liberica".into();
        } else if p.contains("corretto") {
            vendor = "Amazon Corretto".into();
        } else if p.contains("oracle") || p.contains("\\java\\") {
            vendor = "Oracle / OpenJDK".into();
        } else {
            vendor = "OpenJDK".into();
        }
    }
    if arch.is_empty() {
        arch = std::env::consts::ARCH.to_owned();
    }
    (vendor, arch)
}

pub fn probe_java_executable(path: &Path) -> Result<JavaRuntimeInfo, JavaRuntimeError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| JavaRuntimeError::MissingExecutable(path.to_path_buf()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(JavaRuntimeError::MissingExecutable(path.to_path_buf()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(JavaRuntimeError::MissingExecutable(path.to_path_buf()));
        }
    }
    let out = Command::new(path)
        .arg("-version")
        .output()
        .map_err(|e| JavaRuntimeError::ProbeFailed(e.to_string()))?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let major = parse_java_version_output(&combined).ok_or(JavaRuntimeError::UnparseableVersion)?;
    let raw_line = combined.lines().next().unwrap_or("").trim().to_owned();
    let (vendor, arch) = read_release_metadata(path);
    Ok(JavaRuntimeInfo {
        path: path.to_path_buf(),
        major_version: major,
        raw_version: raw_line,
        vendor,
        arch,
        managed_by_outpost: false,
    })
}

pub fn validate_java_compatibility(
    runtime: &JavaRuntimeInfo,
    required_major: u32,
) -> Result<(), JavaRuntimeError> {
    if runtime.major_version < required_major {
        Err(JavaRuntimeError::IncompatibleVersion {
            found: runtime.major_version,
            required: required_major,
        })
    } else {
        Ok(())
    }
}

/// Maximum number of entries allowed inside a managed JRE archive.
pub const MAX_JRE_ZIP_ENTRIES: usize = 10_000;
/// Maximum decompressed size of a single file inside a managed JRE archive (512 MiB).
pub const MAX_JRE_ZIP_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum total decompressed size across an entire managed JRE archive (1 GiB).
pub const MAX_JRE_ZIP_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Trusted hosts permitted for Adoptium metadata and JRE download redirects (HTTPS only).
pub const ALLOWED_ADOPTIUM_HOSTS: &[&str] = &[
    "api.adoptium.net",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

fn is_allowed_adoptium_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    ALLOWED_ADOPTIUM_HOSTS.contains(&lower.as_str())
        || lower.ends_with(".adoptium.net")
        || lower.ends_with(".githubusercontent.com")
}

fn is_reserved_windows_device_name(segment: &str) -> bool {
    let base = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches([' ', '.']);
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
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
            | "COM\u{00B9}"
            | "COM\u{00B2}"
            | "COM\u{00B3}"
            | "LPT\u{00B9}"
            | "LPT\u{00B2}"
            | "LPT\u{00B3}"
    )
}

/// Validates a raw ZIP entry path before stripping its top-level folder segment.
/// Rejects traversal (`..`), absolute paths, Windows drive letters, UNC paths,
/// alternate data streams (`:`), null bytes, ASCII control characters, empty internal
/// segments, trailing dots/spaces, and reserved Windows device names.
pub fn validate_safe_zip_entry_path(raw_name: &str) -> Result<PathBuf, JavaRuntimeError> {
    if raw_name.is_empty()
        || raw_name.starts_with('/')
        || raw_name.starts_with('\\')
        || raw_name.contains(':')
        || raw_name.chars().any(|c| c.is_control())
    {
        return Err(JavaRuntimeError::ExtractFailed(format!(
            "unsafe ZIP entry path rejected: {raw_name}"
        )));
    }
    let normalized = raw_name.replace('\\', "/");
    let trimmed = normalized.strip_suffix('/').unwrap_or(&normalized);
    if trimmed.is_empty() {
        return Err(JavaRuntimeError::ExtractFailed(format!(
            "unsafe ZIP entry path rejected: {raw_name}"
        )));
    }
    for seg in trimmed.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.ends_with('.')
            || seg.ends_with(' ')
            || is_reserved_windows_device_name(seg)
        {
            return Err(JavaRuntimeError::ExtractFailed(format!(
                "unsafe ZIP entry segment rejected: {raw_name}"
            )));
        }
    }
    let stripped = normalized
        .split_once('/')
        .map(|(_, rest)| rest.strip_suffix('/').unwrap_or(rest))
        .unwrap_or(trimmed);
    if stripped.is_empty() {
        return Ok(PathBuf::new());
    }
    validate_safe_relative_path(stripped)
        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))
}

/// Recovers any interrupted runtime replacement where `install_dir` (`temurin-<major>`)
/// is missing or incomplete (lacks expected executable) while a valid
/// `.backup-temurin-<major>-<stamp>` directory exists.
/// Ambiguous or extra backups are never blindly deleted.
pub fn recover_interrupted_runtime_backups(managed_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(managed_dir) else {
        return 0;
    };
    let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    let mut backups: std::collections::BTreeMap<String, Vec<(String, PathBuf)>> =
        std::collections::BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Some(rest) = name_str.strip_prefix(".backup-temurin-") else {
            continue;
        };
        if let Some((major, stamp)) = rest.split_once('-') {
            if !major.is_empty() && major.chars().all(|c| c.is_ascii_digit()) {
                backups
                    .entry(major.to_owned())
                    .or_default()
                    .push((stamp.to_owned(), entry.path()));
            }
        }
    }
    let mut recovered = 0usize;
    for (major, mut list) in backups {
        let install_dir = managed_dir.join(format!("temurin-{major}"));
        let active_exe = install_dir.join("bin").join(exe_name);
        if install_dir.exists() && active_exe.is_file() {
            continue;
        }
        // Pick the newest backup that contains the expected executable (numeric stamp sort).
        list.sort_by(|a, b| {
            let na = a.0.parse::<u128>().ok();
            let nb = b.0.parse::<u128>().ok();
            match (nb, na) {
                (Some(vb), Some(va)) => vb.cmp(&va),
                _ => b.0.cmp(&a.0),
            }
        });
        let Some((_, chosen_backup)) = list
            .into_iter()
            .find(|(_, p)| p.join("bin").join(exe_name).is_file())
        else {
            continue;
        };
        if install_dir.exists() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let corrupt_dir = managed_dir.join(format!(".corrupt-temurin-{major}-{stamp}"));
            if std::fs::rename(&install_dir, &corrupt_dir).is_err() {
                continue;
            }
        }
        if std::fs::rename(&chosen_backup, &install_dir).is_ok() {
            recovered += 1;
        }
    }
    recovered
}

/// Formats a filesystem path for human-readable UI display without altering the
/// underlying path used for I/O, probing, execution, or persistence.
///
/// - Strips Windows extended-length drive prefix `\\?\C:\...` -> `C:\...`
/// - Converts Windows extended-length UNC prefix `\\?\UNC\server\share` -> `\\server\share`
/// - Preserves device paths (`\\.\...`) and any non-standard extended prefixes unchanged.
pub fn format_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return rest.to_owned();
        }
    }
    raw.into_owned()
}

/// Returns the deduplication key for a canonicalized Java executable:
/// - For standard `<home>/bin/<exe>` layouts, returns `<home>` (lowercased on Windows)
///   so `javaw.exe` and `java.exe` inside the same runtime home are treated as one runtime.
/// - Otherwise returns the canonical executable path itself.
fn runtime_dedup_key(canon_exe: &Path) -> PathBuf {
    let key_path = canon_exe
        .parent()
        .filter(|bin| {
            bin.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("bin"))
        })
        .and_then(|bin| bin.parent())
        .unwrap_or(canon_exe);
    if cfg!(windows) {
        PathBuf::from(key_path.to_string_lossy().to_lowercase())
    } else {
        key_path.to_path_buf()
    }
}

/// Scans standard Windows/system Java locations, `JAVA_HOME`, `PATH`, and optional OUTPOST-managed dir.
pub fn detect_java_runtimes() -> Vec<JavaRuntimeInfo> {
    detect_java_runtimes_with_managed(None)
}

pub fn detect_java_runtimes_with_managed(managed_dir: Option<&Path>) -> Vec<JavaRuntimeInfo> {
    let mut candidates = Vec::new();
    let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    let fallback_exe = if cfg!(windows) { "java.exe" } else { "java" };

    if let Some(mdir) = managed_dir {
        let _ = recover_interrupted_runtime_backups(mdir);
        if let Ok(entries) = std::fs::read_dir(mdir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                // Ignore incomplete staging or backup directories from interrupted installs.
                if name_str.starts_with(".staging-")
                    || name_str.starts_with(".backup-")
                    || name_str.starts_with(".corrupt-")
                {
                    continue;
                }
                let bin = entry.path().join("bin");
                candidates.push(bin.join(exe_name));
                candidates.push(bin.join(fallback_exe));
            }
        }
    }

    if let Ok(jh) = std::env::var("JAVA_HOME") {
        let bin = PathBuf::from(jh).join("bin");
        candidates.push(bin.join(exe_name));
        candidates.push(bin.join(fallback_exe));
    }

    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join(fallback_exe));
        }
    }

    #[cfg(windows)]
    {
        let mut bases: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Program Files\Eclipse Adoptium"),
            PathBuf::from(r"C:\Program Files\Microsoft"),
            PathBuf::from(r"C:\Program Files\Java"),
            PathBuf::from(r"C:\Program Files\Zulu"),
            PathBuf::from(r"C:\Program Files\BellSoft"),
            PathBuf::from(r"C:\Program Files\Amazon Corretto"),
            PathBuf::from(r"C:\Program Files\Semeru"),
            PathBuf::from(r"C:\Program Files (x86)\Java"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            bases.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("Eclipse Adoptium"),
            );
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            bases.push(PathBuf::from(profile).join(".jdks"));
        }
        for base in bases {
            if let Ok(entries) = std::fs::read_dir(base) {
                for entry in entries.flatten() {
                    let bin = entry.path().join("bin");
                    candidates.push(bin.join("javaw.exe"));
                    candidates.push(bin.join("java.exe"));
                }
            }
        }
    }

    let managed_canon = managed_dir.and_then(|p| std::fs::canonicalize(p).ok());
    let mut seen_homes = HashSet::new();
    let mut found = Vec::new();
    for cand in candidates {
        let Ok(canon) = std::fs::canonicalize(&cand) else {
            continue;
        };
        let dedup_key = runtime_dedup_key(&canon);
        if seen_homes.contains(&dedup_key) {
            continue;
        }
        if let Ok(mut info) = probe_java_executable(&canon) {
            seen_homes.insert(dedup_key);
            if let Some(ref mc) = managed_canon {
                info.managed_by_outpost = canon.starts_with(mc);
            }
            found.push(info);
        }
    }
    found.sort_by(|a, b| {
        b.major_version
            .cmp(&a.major_version)
            .then_with(|| a.path.cmp(&b.path))
    });
    found
}

/// Selects the best compatible runtime for `required_major`:
/// - Prefers exact major version match first.
/// - For Java 8 legacy versions, prefers 8, then 11..=16, before 17+.
/// - For modern versions (>= 16), selects the lowest version `>= required_major`.
pub fn select_compatible_runtime(
    runtimes: &[JavaRuntimeInfo],
    required_major: u32,
) -> Option<&JavaRuntimeInfo> {
    if let Some(exact) = runtimes.iter().find(|r| r.major_version == required_major) {
        return Some(exact);
    }
    if required_major <= 8 {
        if let Some(mid) = runtimes
            .iter()
            .filter(|r| r.major_version >= required_major && r.major_version <= 16)
            .min_by_key(|r| r.major_version)
        {
            return Some(mid);
        }
    }
    runtimes
        .iter()
        .filter(|r| r.major_version >= required_major)
        .min_by_key(|r| r.major_version)
}

/// Estimates the required Java major version from a Minecraft version ID when metadata is not yet cached.
pub fn estimate_required_java_major(version_id: &str) -> u32 {
    let clean = version_id.trim();
    if let Some(rest) = clean.strip_prefix("1.") {
        let mut parts = rest.split(['.', '-', ' ']);
        let minor: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let patch: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        if minor > 20 || (minor == 20 && patch >= 5) {
            return 21;
        }
        if minor >= 18 {
            return 17;
        }
        if minor == 17 {
            return 16;
        }
        return 8;
    }
    // Modern snapshots (24w14a+) require Java 21
    if clean.len() >= 3 {
        if let Ok(yr) = clean[..2].parse::<u32>() {
            if yr >= 24 {
                return 21;
            }
            if yr >= 22 {
                return 17;
            }
        }
    }
    21
}

/// Downloads, SHA-256 verifies, extracts, and probes an official Eclipse Temurin JRE
/// for `major_version` into `<managed_dir>/temurin-<major_version>`.
pub async fn download_managed_temurin_jre<F>(
    major_version: u32,
    managed_dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<JavaRuntimeInfo, JavaRuntimeError>
where
    F: FnMut(JavaDownloadProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(JavaRuntimeError::Cancelled);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(15))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects downloading Java runtime");
            }
            if is_allowed_adoptium_url(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("blocked redirect to untrusted Java download host")
            }
        }))
        .user_agent("OUTPOST-Launcher/1.0")
        .build()
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;

    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        "x86" => "x86",
        _ => "x64",
    };
    let os = if cfg!(windows) { "windows" } else { "linux" };
    let api_url = format!(
        "{ADOPTIUM_API_BASE}/{major_version}/hotspot?architecture={arch}&image_type=jre&os={os}&vendor=eclipse"
    );

    on_progress(JavaDownloadProgress {
        stage: format!("Querying Eclipse Temurin Java {major_version} metadata..."),
        bytes_downloaded: 0,
        total_bytes: None,
    });

    let meta_resp = client
        .get(&api_url)
        .send()
        .await
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
    if !meta_resp.status().is_success() {
        return Err(JavaRuntimeError::DownloadFailed(format!(
            "Adoptium API returned HTTP {}",
            meta_resp.status()
        )));
    }
    let meta_bytes = meta_resp
        .bytes()
        .await
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
    let meta_json: serde_json::Value = serde_json::from_slice(&meta_bytes)
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
    let pkg = meta_json
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("binary"))
        .and_then(|b| b.get("package"))
        .ok_or_else(|| {
            JavaRuntimeError::DownloadFailed(format!(
                "No official Temurin Java {major_version} JRE package found for {os}/{arch}"
            ))
        })?;

    let download_url = pkg
        .get("link")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("https://"))
        .ok_or_else(|| JavaRuntimeError::DownloadFailed("missing HTTPS package link".into()))?;
    let expected_sha256 = pkg
        .get("checksum")
        .and_then(|v| v.as_str())
        .ok_or_else(|| JavaRuntimeError::DownloadFailed("missing package SHA-256 checksum".into()))?
        .to_owned();
    let total_size = pkg.get("size").and_then(|v| v.as_u64());

    on_progress(JavaDownloadProgress {
        stage: format!("Downloading Eclipse Temurin Java {major_version}..."),
        bytes_downloaded: 0,
        total_bytes: total_size,
    });

    let mut resp = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(JavaRuntimeError::DownloadFailed(format!(
            "Temurin download returned HTTP {}",
            resp.status()
        )));
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_archive = managed_dir.join(format!(
        ".download-temurin-{major_version}-{stamp}.zip.part"
    ));
    let staging_dir = managed_dir.join(format!(".staging-temurin-{major_version}-{stamp}"));
    let backup_dir = managed_dir.join(format!(".backup-temurin-{major_version}-{stamp}"));
    let install_dir = managed_dir.join(format!("temurin-{major_version}"));

    let mut bytes_downloaded: u64 = 0;
    let mut hasher = Sha256::new();
    let write_res = (|| -> Result<(), JavaRuntimeError> {
        std::fs::create_dir_all(managed_dir)
            .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        return Err(err);
    }

    let mut file = std::fs::File::create(&temp_archive)
        .map_err(|e| JavaRuntimeError::DownloadFailed(e.to_string()))?;
    loop {
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&temp_archive);
                return Err(JavaRuntimeError::DownloadFailed(e.to_string()));
            }
        };
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&temp_archive);
            return Err(JavaRuntimeError::Cancelled);
        }
        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk) {
            drop(file);
            let _ = std::fs::remove_file(&temp_archive);
            return Err(JavaRuntimeError::DownloadFailed(e.to_string()));
        }
        bytes_downloaded += chunk.len() as u64;
        on_progress(JavaDownloadProgress {
            stage: format!("Downloading Eclipse Temurin Java {major_version}..."),
            bytes_downloaded,
            total_bytes: total_size,
        });
    }
    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = std::fs::remove_file(&temp_archive);
        return Err(JavaRuntimeError::DownloadFailed(e.to_string()));
    }
    drop(file);

    on_progress(JavaDownloadProgress {
        stage: format!("Verifying SHA-256 checksum for Java {major_version}..."),
        bytes_downloaded,
        total_bytes: total_size,
    });
    let actual_sha256 = hex::encode(hasher.finalize());
    if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
        let _ = std::fs::remove_file(&temp_archive);
        return Err(JavaRuntimeError::ChecksumMismatch {
            expected: expected_sha256,
            actual: actual_sha256,
        });
    }

    on_progress(JavaDownloadProgress {
        stage: format!("Extracting Java {major_version} runtime to staging..."),
        bytes_downloaded,
        total_bytes: total_size,
    });

    let extract_res = extract_zip_file_strip_root(&temp_archive, &staging_dir);
    let _ = std::fs::remove_file(&temp_archive);
    if let Err(e) = extract_res {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    let staged_exe = staging_dir.join("bin").join(exe_name);
    let probed = match probe_java_executable(&staged_exe) {
        Ok(info) if info.major_version == major_version => info,
        Ok(info) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(JavaRuntimeError::IncompatibleVersion {
                found: info.major_version,
                required: major_version,
            });
        }
        Err(err) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };

    if let Err(e) = replace_managed_runtime_dir_safely(&staging_dir, &install_dir, &backup_dir) {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(e);
    }

    let mut info = probed;
    info.path = install_dir.join("bin").join(exe_name);
    info.managed_by_outpost = true;
    Ok(info)
}

/// Safely swaps a validated `staging_dir` into `install_dir` using `backup_dir`
/// so any failure preserves or restores the previously working runtime.
pub fn replace_managed_runtime_dir_safely(
    staging_dir: &Path,
    install_dir: &Path,
    backup_dir: &Path,
) -> Result<(), JavaRuntimeError> {
    if !staging_dir.is_dir() {
        return Err(JavaRuntimeError::ExtractFailed(
            "staging runtime directory does not exist".into(),
        ));
    }
    let had_existing = install_dir.exists();
    if had_existing {
        std::fs::rename(install_dir, backup_dir).map_err(|e| {
            JavaRuntimeError::ExtractFailed(format!(
                "could not back up existing Java runtime before replacement: {e}"
            ))
        })?;
    }
    if let Err(e) = std::fs::rename(staging_dir, install_dir) {
        if had_existing && backup_dir.exists() {
            return match std::fs::rename(backup_dir, install_dir) {
                Ok(()) => Err(JavaRuntimeError::ExtractFailed(format!(
                    "failed to promote staged Java runtime (previous runtime restored): {e}"
                ))),
                Err(restore_err) => Err(JavaRuntimeError::ExtractFailed(format!(
                    "failed to promote staged Java runtime ({e}); backup restore also failed ({restore_err}); backup preserved at {}",
                    backup_dir.display()
                ))),
            };
        }
        return Err(JavaRuntimeError::ExtractFailed(format!(
            "failed to promote staged Java runtime: {e}"
        )));
    }
    if had_existing && backup_dir.exists() {
        let _ = std::fs::remove_dir_all(backup_dir);
    }
    Ok(())
}

/// Safely removes an OUTPOST-managed runtime directory after verifying it resides inside `managed_dir`.
pub fn remove_managed_runtime(
    managed_dir: &Path,
    runtime_exe: &Path,
) -> Result<(), JavaRuntimeError> {
    let managed_canon = std::fs::canonicalize(managed_dir)
        .map_err(|_| JavaRuntimeError::NotManagedRuntime(runtime_exe.to_path_buf()))?;
    let exe_canon = std::fs::canonicalize(runtime_exe)
        .map_err(|_| JavaRuntimeError::MissingExecutable(runtime_exe.to_path_buf()))?;
    if !exe_canon.starts_with(&managed_canon) {
        return Err(JavaRuntimeError::NotManagedRuntime(
            runtime_exe.to_path_buf(),
        ));
    }
    let runtime_root = exe_canon
        .parent()
        .and_then(|b| b.parent())
        .ok_or_else(|| JavaRuntimeError::NotManagedRuntime(runtime_exe.to_path_buf()))?;
    if runtime_root == managed_canon || !runtime_root.starts_with(&managed_canon) {
        return Err(JavaRuntimeError::NotManagedRuntime(
            runtime_exe.to_path_buf(),
        ));
    }
    std::fs::remove_dir_all(runtime_root)
        .map_err(|e| JavaRuntimeError::ExtractFailed(format!("failed to remove runtime: {e}")))
}

/// Maximum allowed compression ratio (uncompressed / compressed) for entries > 1 MiB.
const MAX_JRE_ZIP_COMPRESSION_RATIO: u64 = 200;
/// Threshold above which the compression-ratio guard is enforced (1 MiB).
const ZIP_RATIO_CHECK_THRESHOLD_BYTES: u64 = 1024 * 1024;
/// Maximum allowed Central Directory size in bytes (16 MiB) to bound metadata memory.
const MAX_JRE_ZIP_CD_BYTES: u64 = 16 * 1024 * 1024;
/// Streaming buffer size used for file-backed ZIP extraction (64 KiB).
const ZIP_STREAM_BUF_BYTES: usize = 64 * 1024;

const ZIP_FLAG_DATA_DESCRIPTOR: u16 = 1 << 3;
const ZIP_FLAG_UTF8: u16 = 1 << 11;
/// Permitted general-purpose bit flags: deflate options (bits 1, 2), data descriptor (bit 3), UTF-8 (bit 11).
const ZIP_ALLOWED_FLAGS: u16 = (1 << 1) | (1 << 2) | ZIP_FLAG_DATA_DESCRIPTOR | ZIP_FLAG_UTF8;
const ZIP64_EXTRA_ID: u16 = 0x0001;

const ZIP_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP_CD_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const ZIP_LFH_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const ZIP_DD_SIG: [u8; 4] = [0x50, 0x4b, 0x07, 0x08];
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];

struct ZipEntryMeta {
    rel: PathBuf,
    is_dir: bool,
    flags: u16,
    method: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    local_offset: u64,
    cd_name_offset: u64,
    cd_name_len: u16,
    data_start: u64,
}

fn validate_extra_field_no_zip64(extra: &[u8]) -> Result<(), JavaRuntimeError> {
    let mut off = 0usize;
    while off < extra.len() {
        if off + 4 > extra.len() {
            return Err(JavaRuntimeError::ExtractFailed(
                "truncated ZIP extra field header".into(),
            ));
        }
        let header_id = u16::from_le_bytes([extra[off], extra[off + 1]]);
        let data_size = u16::from_le_bytes([extra[off + 2], extra[off + 3]]) as usize;
        off += 4;
        if off + data_size > extra.len() {
            return Err(JavaRuntimeError::ExtractFailed(
                "truncated ZIP extra field payload".into(),
            ));
        }
        if header_id == ZIP64_EXTRA_ID {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP64 archives are not supported".into(),
            ));
        }
        off += data_size;
    }
    Ok(())
}

fn check_compression_ratio(uncomp: u64, comp: u64) -> Result<(), JavaRuntimeError> {
    if uncomp > ZIP_RATIO_CHECK_THRESHOLD_BYTES {
        if comp == 0 {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP entry exceeded maximum safe compression ratio".into(),
            ));
        }
        let max_allowed = (comp as u128) * (MAX_JRE_ZIP_COMPRESSION_RATIO as u128);
        if (uncomp as u128) > max_allowed {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP entry exceeded maximum safe compression ratio".into(),
            ));
        }
    }
    Ok(())
}

fn insert_parent_dirs(
    rel_key: &str,
    seen_files: &HashSet<String>,
    seen_dirs: &mut HashSet<String>,
) -> Result<(), JavaRuntimeError> {
    let mut idx = 0;
    while let Some(slash) = rel_key[idx..].find('/') {
        let dir_key = &rel_key[..idx + slash];
        if seen_files.contains(dir_key) {
            return Err(JavaRuntimeError::ExtractFailed(format!(
                "ZIP file/directory collision rejected: {rel_key}"
            )));
        }
        seen_dirs.insert(dir_key.to_owned());
        idx += slash + 1;
    }
    Ok(())
}

fn normalize_rel_key(rel: &Path) -> String {
    let mut out = String::new();
    for (i, comp) in rel.components().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&comp.as_os_str().to_string_lossy().to_lowercase());
    }
    out
}

/// Path-traversal-safe, file-backed streaming ZIP extractor using the Central Directory.
///
/// Supported features:
/// - Standard (non-ZIP64), single-disk ZIP archives
/// - Stored (`method = 0`) and Deflate (`method = 8`) entries
/// - Optional data descriptors (bit 3) with or without `0x08074b50` signature
/// - UTF-8 filenames (non-ASCII requires bit 11)
/// - Single top-level folder stripping
///
/// Rejected structures:
/// - ZIP64 EOCD/sentinels/extra fields (`0x0001`), multi-disk archives, trailing garbage
/// - Encryption, patched data, or other unsupported general-purpose flags
/// - Non-zero-CRC mismatch, declared/actual size mismatch, trailing compressed bytes
/// - Overlapping local-file / data / descriptor / central-directory regions
/// - Traversal, absolute/drive/UNC paths, ADS (`:`), control chars, trailing `.`/` `,
///   reserved Windows device names, case-insensitive duplicates, file/directory collisions
/// - Unix symlinks/special files and Windows reparse points
///
/// Memory & size bounds:
/// - Max entries: `MAX_JRE_ZIP_ENTRIES` (10,000)
/// - Max Central Directory metadata: `MAX_JRE_ZIP_CD_BYTES` (16 MiB)
/// - Max single decompressed entry: `MAX_JRE_ZIP_ENTRY_BYTES` (512 MiB)
/// - Max total decompressed output: `MAX_JRE_ZIP_TOTAL_BYTES` (1 GiB)
/// - Max compression ratio (> 1 MiB): `MAX_JRE_ZIP_COMPRESSION_RATIO` (200:1)
/// - Fixed streaming I/O buffer: `ZIP_STREAM_BUF_BYTES` (64 KiB)
///
/// Note: `canonicalize` + `starts_with` checks cannot completely eliminate TOCTOU races if
/// another local process mutates directories concurrently inside `dest_dir`. Always extract
/// into a fresh, private staging directory.
pub fn extract_zip_file_strip_root(
    zip_path: &Path,
    dest_dir: &Path,
) -> Result<(), JavaRuntimeError> {
    let mut file = std::fs::File::open(zip_path)
        .map_err(|e| JavaRuntimeError::ExtractFailed(format!("failed to open archive: {e}")))?;
    let total_len = file
        .metadata()
        .map_err(|e| JavaRuntimeError::ExtractFailed(format!("failed to stat archive: {e}")))?
        .len();
    extract_zip_reader_strip_root(&mut file, total_len, dest_dir)
}

/// Byte-slice convenience wrapper delegating to the same verified streaming extractor.
pub fn extract_zip_strip_root(zip_bytes: &[u8], dest_dir: &Path) -> Result<(), JavaRuntimeError> {
    let len = zip_bytes.len() as u64;
    let mut cursor = Cursor::new(zip_bytes);
    extract_zip_reader_strip_root(&mut cursor, len, dest_dir)
}

fn extract_zip_reader_strip_root<R: Read + Seek>(
    reader: &mut R,
    archive_len: u64,
    dest_dir: &Path,
) -> Result<(), JavaRuntimeError> {
    if archive_len < 22 {
        return Err(JavaRuntimeError::ExtractFailed(
            "missing ZIP central directory".into(),
        ));
    }

    // Locate and strictly validate End of Central Directory (EOCD: 0x06054b50).
    let tail_len = archive_len.min(22 + 65_535) as usize;
    let tail_start = archive_len - tail_len as u64;
    reader
        .seek(SeekFrom::Start(tail_start))
        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
    let mut tail = vec![0u8; tail_len];
    reader
        .read_exact(&mut tail)
        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;

    let mut eocd_rel = None;
    let mut i = tail.len() - 22;
    loop {
        if tail[i..i + 4] == ZIP_EOCD_SIG {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd_rel = Some(i);
                break;
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    let eocd = eocd_rel
        .ok_or_else(|| JavaRuntimeError::ExtractFailed("missing or invalid ZIP EOCD".into()))?;

    if eocd >= 20 && tail[eocd - 20..eocd - 16] == ZIP64_LOCATOR_SIG {
        return Err(JavaRuntimeError::ExtractFailed(
            "ZIP64 archives are not supported".into(),
        ));
    }

    let disk_num = u16::from_le_bytes([tail[eocd + 4], tail[eocd + 5]]);
    let cd_disk = u16::from_le_bytes([tail[eocd + 6], tail[eocd + 7]]);
    let disk_entries = u16::from_le_bytes([tail[eocd + 8], tail[eocd + 9]]);
    let total_entries = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]);
    let cd_size = u32::from_le_bytes([
        tail[eocd + 12],
        tail[eocd + 13],
        tail[eocd + 14],
        tail[eocd + 15],
    ]);
    let cd_offset = u32::from_le_bytes([
        tail[eocd + 16],
        tail[eocd + 17],
        tail[eocd + 18],
        tail[eocd + 19],
    ]);

    if disk_num != 0 || cd_disk != 0 || disk_entries != total_entries {
        return Err(JavaRuntimeError::ExtractFailed(
            "multi-disk ZIP archives are not supported".into(),
        ));
    }
    if total_entries == u16::MAX || cd_size == u32::MAX || cd_offset == u32::MAX {
        return Err(JavaRuntimeError::ExtractFailed(
            "ZIP64 archives are not supported".into(),
        ));
    }
    let total_entries = total_entries as usize;
    if total_entries > MAX_JRE_ZIP_ENTRIES {
        return Err(JavaRuntimeError::ExtractFailed(format!(
            "ZIP archive exceeded maximum entry count ({total_entries} > {MAX_JRE_ZIP_ENTRIES})"
        )));
    }
    let cd_size = cd_size as u64;
    let cd_offset = cd_offset as u64;
    if cd_size > MAX_JRE_ZIP_CD_BYTES {
        return Err(JavaRuntimeError::ExtractFailed(
            "ZIP central directory exceeded maximum allowed size".into(),
        ));
    }
    let eocd_abs = tail_start + eocd as u64;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| JavaRuntimeError::ExtractFailed("ZIP central directory overflow".into()))?;
    if cd_end != eocd_abs {
        return Err(JavaRuntimeError::ExtractFailed(
            "ZIP central directory bounds do not match EOCD".into(),
        ));
    }
    if total_entries == 0 && cd_size != 0 {
        return Err(JavaRuntimeError::ExtractFailed(
            "ZIP archive declares zero entries with non-empty central directory".into(),
        ));
    }

    // Pass 1: Parse and validate all Central Directory entries before writing any files.
    let mut entries = Vec::with_capacity(total_entries.min(256));
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut declared_total_bytes: u64 = 0;
    let mut pos = cd_offset;

    for _ in 0..total_entries {
        if pos.saturating_add(46) > cd_end {
            return Err(JavaRuntimeError::ExtractFailed(
                "corrupt ZIP central directory entry".into(),
            ));
        }
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        let mut cd_hdr = [0u8; 46];
        reader
            .read_exact(&mut cd_hdr)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if cd_hdr[0..4] != ZIP_CD_SIG {
            return Err(JavaRuntimeError::ExtractFailed(
                "corrupt ZIP central directory entry".into(),
            ));
        }

        let version_made_by = u16::from_le_bytes([cd_hdr[4], cd_hdr[5]]);
        let flags = u16::from_le_bytes([cd_hdr[8], cd_hdr[9]]);
        let method = u16::from_le_bytes([cd_hdr[10], cd_hdr[11]]);
        let crc32 = u32::from_le_bytes([cd_hdr[16], cd_hdr[17], cd_hdr[18], cd_hdr[19]]);
        let comp_size = u32::from_le_bytes([cd_hdr[20], cd_hdr[21], cd_hdr[22], cd_hdr[23]]);
        let uncomp_size = u32::from_le_bytes([cd_hdr[24], cd_hdr[25], cd_hdr[26], cd_hdr[27]]);
        let name_len = u16::from_le_bytes([cd_hdr[28], cd_hdr[29]]);
        let extra_len = u16::from_le_bytes([cd_hdr[30], cd_hdr[31]]);
        let comment_len = u16::from_le_bytes([cd_hdr[32], cd_hdr[33]]);
        let disk_start = u16::from_le_bytes([cd_hdr[34], cd_hdr[35]]);
        let external_attr = u32::from_le_bytes([cd_hdr[38], cd_hdr[39], cd_hdr[40], cd_hdr[41]]);
        let local_offset = u32::from_le_bytes([cd_hdr[42], cd_hdr[43], cd_hdr[44], cd_hdr[45]]);

        if disk_start != 0 {
            return Err(JavaRuntimeError::ExtractFailed(
                "multi-disk ZIP entry is not supported".into(),
            ));
        }
        if flags & !ZIP_ALLOWED_FLAGS != 0 {
            return Err(JavaRuntimeError::ExtractFailed(format!(
                "unsupported ZIP general-purpose flags: 0x{flags:04x}"
            )));
        }
        if method != 0 && method != 8 {
            return Err(JavaRuntimeError::ExtractFailed(format!(
                "unsupported ZIP compression method {method}"
            )));
        }
        if comp_size == u32::MAX || uncomp_size == u32::MAX || local_offset == u32::MAX {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP64 archives are not supported".into(),
            ));
        }

        // Reject Unix symlinks and special files, and Windows reparse points.
        let host_os = version_made_by >> 8;
        let unix_mode = external_attr >> 16;
        let unix_type = unix_mode & 0o170000;
        if unix_type == 0o120000 {
            return Err(JavaRuntimeError::ExtractFailed(
                "symbolic link entry rejected in Java archive".into(),
            ));
        }
        if (host_os == 3 || unix_type != 0)
            && unix_type != 0
            && unix_type != 0o100000
            && unix_type != 0o040000
        {
            return Err(JavaRuntimeError::ExtractFailed(
                "special file entry rejected in Java archive".into(),
            ));
        }
        if (host_os == 0 || host_os == 10) && (external_attr & 0x0400) != 0 {
            return Err(JavaRuntimeError::ExtractFailed(
                "Windows reparse point entry rejected in Java archive".into(),
            ));
        }

        let cd_name_offset = pos + 46;
        let next_pos = cd_name_offset
            .saturating_add(name_len as u64)
            .saturating_add(extra_len as u64)
            .saturating_add(comment_len as u64);
        if next_pos > cd_end {
            return Err(JavaRuntimeError::ExtractFailed(
                "truncated ZIP central directory record".into(),
            ));
        }

        let mut name_bytes = vec![0u8; name_len as usize];
        reader
            .read_exact(&mut name_bytes)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        let raw_name = std::str::from_utf8(&name_bytes)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if !raw_name.is_ascii() && (flags & ZIP_FLAG_UTF8) == 0 {
            return Err(JavaRuntimeError::ExtractFailed(
                "non-ASCII ZIP entry name missing UTF-8 flag".into(),
            ));
        }

        if extra_len > 0 {
            let mut extra_bytes = vec![0u8; extra_len as usize];
            reader
                .read_exact(&mut extra_bytes)
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
            validate_extra_field_no_zip64(&extra_bytes)?;
        }

        pos = next_pos;

        let comp_size = comp_size as u64;
        let uncomp_size = uncomp_size as u64;
        let local_offset = local_offset as u64;
        let is_dir = raw_name.ends_with('/');
        let rel = validate_safe_zip_entry_path(raw_name)?;

        if is_dir {
            if unix_type == 0o100000 {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "regular file marked as directory in ZIP: {raw_name}"
                )));
            }
            if uncomp_size != 0 || (method == 0 && comp_size != 0) {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "non-empty directory entry rejected: {raw_name}"
                )));
            }
            if !rel.as_os_str().is_empty() {
                let rel_key = normalize_rel_key(&rel);
                if seen_files.contains(&rel_key) {
                    return Err(JavaRuntimeError::ExtractFailed(format!(
                        "ZIP file/directory collision rejected: {raw_name}"
                    )));
                }
                insert_parent_dirs(&rel_key, &seen_files, &mut seen_dirs)?;
                seen_dirs.insert(rel_key);
            }
        } else {
            if rel.as_os_str().is_empty() {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "unsafe ZIP entry path rejected: {raw_name}"
                )));
            }
            if method == 0 && comp_size != uncomp_size {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "stored ZIP entry has mismatched sizes: {raw_name}"
                )));
            }
            if uncomp_size > MAX_JRE_ZIP_ENTRY_BYTES {
                return Err(JavaRuntimeError::ExtractFailed(
                    "ZIP entry exceeded safety size limit".into(),
                ));
            }
            declared_total_bytes = declared_total_bytes
                .checked_add(uncomp_size)
                .ok_or_else(|| JavaRuntimeError::ExtractFailed("ZIP total size overflow".into()))?;
            if declared_total_bytes > MAX_JRE_ZIP_TOTAL_BYTES {
                return Err(JavaRuntimeError::ExtractFailed(
                    "ZIP extraction exceeded safety size limit".into(),
                ));
            }
            if method == 8 {
                check_compression_ratio(uncomp_size, comp_size)?;
            }
            let rel_key = normalize_rel_key(&rel);
            if seen_files.contains(&rel_key) {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "duplicate or case-colliding ZIP entry rejected: {raw_name}"
                )));
            }
            if seen_dirs.contains(&rel_key) {
                return Err(JavaRuntimeError::ExtractFailed(format!(
                    "ZIP file/directory collision rejected: {raw_name}"
                )));
            }
            insert_parent_dirs(&rel_key, &seen_files, &mut seen_dirs)?;
            seen_files.insert(rel_key);
        }

        entries.push(ZipEntryMeta {
            rel,
            is_dir,
            flags,
            method,
            crc32,
            comp_size,
            uncomp_size,
            local_offset,
            cd_name_offset,
            cd_name_len: name_len,
            data_start: 0,
        });
    }

    if pos != cd_end {
        return Err(JavaRuntimeError::ExtractFailed(
            "unexpected trailing bytes in ZIP central directory".into(),
        ));
    }

    // Pass 2: Cross-check all Local File Headers, data descriptors, and non-overlapping spans.
    let mut spans: Vec<(u64, u64)> = Vec::with_capacity(entries.len());
    for entry in &mut entries {
        let lfh_end = entry
            .local_offset
            .checked_add(30)
            .ok_or_else(|| JavaRuntimeError::ExtractFailed("ZIP local header overflow".into()))?;
        if lfh_end > cd_offset {
            return Err(JavaRuntimeError::ExtractFailed(
                "corrupt ZIP local file header".into(),
            ));
        }
        reader
            .seek(SeekFrom::Start(entry.local_offset))
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        let mut l_hdr = [0u8; 30];
        reader
            .read_exact(&mut l_hdr)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if l_hdr[0..4] != ZIP_LFH_SIG {
            return Err(JavaRuntimeError::ExtractFailed(
                "corrupt ZIP local file header".into(),
            ));
        }
        let l_flags = u16::from_le_bytes([l_hdr[6], l_hdr[7]]);
        let l_method = u16::from_le_bytes([l_hdr[8], l_hdr[9]]);
        let l_crc32 = u32::from_le_bytes([l_hdr[14], l_hdr[15], l_hdr[16], l_hdr[17]]);
        let l_comp = u32::from_le_bytes([l_hdr[18], l_hdr[19], l_hdr[20], l_hdr[21]]);
        let l_uncomp = u32::from_le_bytes([l_hdr[22], l_hdr[23], l_hdr[24], l_hdr[25]]);
        let l_name_len = u16::from_le_bytes([l_hdr[26], l_hdr[27]]);
        let l_extra_len = u16::from_le_bytes([l_hdr[28], l_hdr[29]]);

        if l_flags != entry.flags || l_method != entry.method {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP local header does not match central directory".into(),
            ));
        }
        if l_name_len != entry.cd_name_len {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP local filename length does not match central directory".into(),
            ));
        }

        let data_start = lfh_end
            .checked_add(l_name_len as u64)
            .and_then(|v| v.checked_add(l_extra_len as u64))
            .ok_or_else(|| JavaRuntimeError::ExtractFailed("ZIP local header overflow".into()))?;
        let data_end = data_start
            .checked_add(entry.comp_size)
            .ok_or_else(|| JavaRuntimeError::ExtractFailed("ZIP entry payload overflow".into()))?;
        if data_end > cd_offset {
            return Err(JavaRuntimeError::ExtractFailed(
                "truncated or out-of-bounds ZIP entry payload".into(),
            ));
        }

        let mut l_name = vec![0u8; l_name_len as usize];
        reader
            .read_exact(&mut l_name)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if l_extra_len > 0 {
            let mut l_extra = vec![0u8; l_extra_len as usize];
            reader
                .read_exact(&mut l_extra)
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
            validate_extra_field_no_zip64(&l_extra)?;
        }

        reader
            .seek(SeekFrom::Start(entry.cd_name_offset))
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        let mut cd_name = vec![0u8; entry.cd_name_len as usize];
        reader
            .read_exact(&mut cd_name)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if l_name != cd_name {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP local filename does not match central directory".into(),
            ));
        }

        let mut entry_end = data_end;
        if (entry.flags & ZIP_FLAG_DATA_DESCRIPTOR) != 0 {
            if (l_crc32 != 0 || l_comp != 0 || l_uncomp != 0)
                && (l_crc32 != entry.crc32
                    || l_comp as u64 != entry.comp_size
                    || l_uncomp as u64 != entry.uncomp_size)
            {
                return Err(JavaRuntimeError::ExtractFailed(
                    "inconsistent ZIP local header with data descriptor flag".into(),
                ));
            }
            if data_end.saturating_add(12) > cd_offset {
                return Err(JavaRuntimeError::ExtractFailed(
                    "truncated ZIP data descriptor".into(),
                ));
            }
            reader
                .seek(SeekFrom::Start(data_end))
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
            let mut dd = [0u8; 16];
            reader.read_exact(&mut dd[..12]).map_err(|_| {
                JavaRuntimeError::ExtractFailed("truncated ZIP data descriptor".into())
            })?;
            // Handle both optional-signature (16-byte) and signatureless (12-byte) descriptors,
            // including the edge case where a legitimate CRC-32 equals 0x08074b50 (ZIP_DD_SIG).
            let unsigned_crc = u32::from_le_bytes([dd[0], dd[1], dd[2], dd[3]]);
            let unsigned_comp = u32::from_le_bytes([dd[4], dd[5], dd[6], dd[7]]) as u64;
            let unsigned_uncomp = u32::from_le_bytes([dd[8], dd[9], dd[10], dd[11]]) as u64;
            let unsigned_matches = unsigned_crc == entry.crc32
                && unsigned_comp == entry.comp_size
                && unsigned_uncomp == entry.uncomp_size;

            let (dd_crc, dd_comp, dd_uncomp, dd_len) = if unsigned_matches {
                (unsigned_crc, unsigned_comp, unsigned_uncomp, 12u64)
            } else if dd[0..4] == ZIP_DD_SIG {
                if data_end.saturating_add(16) > cd_offset {
                    return Err(JavaRuntimeError::ExtractFailed(
                        "truncated ZIP data descriptor".into(),
                    ));
                }
                reader
                    .read_exact(&mut dd[12..16])
                    .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
                (
                    u32::from_le_bytes([dd[4], dd[5], dd[6], dd[7]]),
                    u32::from_le_bytes([dd[8], dd[9], dd[10], dd[11]]) as u64,
                    u32::from_le_bytes([dd[12], dd[13], dd[14], dd[15]]) as u64,
                    16u64,
                )
            } else {
                (unsigned_crc, unsigned_comp, unsigned_uncomp, 12u64)
            };
            if dd_crc != entry.crc32 || dd_comp != entry.comp_size || dd_uncomp != entry.uncomp_size
            {
                return Err(JavaRuntimeError::ExtractFailed(
                    "ZIP data descriptor does not match central directory".into(),
                ));
            }
            entry_end = data_end + dd_len;
        } else if l_crc32 != entry.crc32
            || l_comp as u64 != entry.comp_size
            || l_uncomp as u64 != entry.uncomp_size
        {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP local header sizes/CRC do not match central directory".into(),
            ));
        }

        entry.data_start = data_start;
        spans.push((entry.local_offset, entry_end));
    }

    spans.sort_unstable_by_key(|s| s.0);
    for pair in spans.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(JavaRuntimeError::ExtractFailed(
                "overlapping ZIP archive regions rejected".into(),
            ));
        }
    }

    // Pass 3: Stream extraction into dest_dir with bounded buffer, CRC-32, exact size & create_new.
    let created_dest = !dest_dir.exists();
    if !created_dest {
        let meta = std::fs::symlink_metadata(dest_dir)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(JavaRuntimeError::ExtractFailed(
                "refusing to extract into symlink destination directory".into(),
            ));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(JavaRuntimeError::ExtractFailed(
                    "refusing to extract into Windows reparse point directory".into(),
                ));
            }
        }
    }
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
    let dest_canon = std::fs::canonicalize(dest_dir)
        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;

    let mut total_extracted_bytes: u64 = 0;
    let mut stream_buf = vec![0u8; ZIP_STREAM_BUF_BYTES];
    let mut created_files: Vec<PathBuf> = Vec::new();

    let extract_result = (|| -> Result<(), JavaRuntimeError> {
        for entry in &entries {
            if entry.is_dir {
                if !entry.rel.as_os_str().is_empty() {
                    let dir_path = dest_dir.join(&entry.rel);
                    std::fs::create_dir_all(&dir_path)
                        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
                    let dir_canon = std::fs::canonicalize(&dir_path)
                        .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
                    if !dir_canon.starts_with(&dest_canon) {
                        return Err(JavaRuntimeError::ExtractFailed(
                            "ZIP directory escapes staging directory".into(),
                        ));
                    }
                }
                continue;
            }

            let out_path = dest_dir.join(&entry.rel);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
                let parent_canon = std::fs::canonicalize(parent)
                    .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
                if !parent_canon.starts_with(&dest_canon) {
                    return Err(JavaRuntimeError::ExtractFailed(
                        "ZIP entry escapes staging directory".into(),
                    ));
                }
            }
            let mut out_file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&out_path)
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
            created_files.push(out_path.clone());

            reader
                .seek(SeekFrom::Start(entry.data_start))
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;

            let mut entry_bytes: u64 = 0;
            let mut crc = Crc::new();
            let mut limited = reader.by_ref().take(entry.comp_size);
            let res = match entry.method {
                0 => {
                    let r = copy_bounded(
                        &mut limited,
                        &mut out_file,
                        &mut stream_buf,
                        &mut entry_bytes,
                        &mut total_extracted_bytes,
                        &mut crc,
                        None,
                    );
                    if r.is_ok() && limited.limit() != 0 {
                        Err(JavaRuntimeError::ExtractFailed(
                            "truncated stored ZIP entry".into(),
                        ))
                    } else {
                        r
                    }
                }
                8 => {
                    let buf_reader = BufReader::with_capacity(8 * 1024, limited);
                    let mut dec = DeflateDecoder::new(buf_reader);
                    let r = copy_bounded(
                        &mut dec,
                        &mut out_file,
                        &mut stream_buf,
                        &mut entry_bytes,
                        &mut total_extracted_bytes,
                        &mut crc,
                        Some(entry.comp_size),
                    );
                    if r.is_ok() {
                        let rem_buf = dec.into_inner();
                        let has_buffered = !rem_buf.buffer().is_empty();
                        let has_unread = rem_buf.into_inner().limit() != 0;
                        if has_buffered || has_unread {
                            Err(JavaRuntimeError::ExtractFailed(
                                "unexpected trailing bytes in compressed ZIP entry".into(),
                            ))
                        } else {
                            r
                        }
                    } else {
                        r
                    }
                }
                other => Err(JavaRuntimeError::ExtractFailed(format!(
                    "unsupported ZIP compression method {other}"
                ))),
            };
            if let Err(e) = res {
                drop(out_file);
                let _ = std::fs::remove_file(&out_path);
                return Err(e);
            }
            if entry_bytes != entry.uncomp_size {
                drop(out_file);
                let _ = std::fs::remove_file(&out_path);
                return Err(JavaRuntimeError::ExtractFailed(
                    "ZIP entry decompressed size mismatch".into(),
                ));
            }
            if crc.sum() != entry.crc32 {
                drop(out_file);
                let _ = std::fs::remove_file(&out_path);
                return Err(JavaRuntimeError::ExtractFailed(
                    "ZIP entry CRC-32 mismatch".into(),
                ));
            }
            out_file
                .flush()
                .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        }
        Ok(())
    })();

    if extract_result.is_err() {
        for path in &created_files {
            let _ = std::fs::remove_file(path);
        }
        if created_dest {
            let _ = std::fs::remove_dir_all(dest_dir);
        }
    }
    extract_result
}

fn copy_bounded<R: Read, W: Write>(
    src: &mut R,
    dst: &mut W,
    buf: &mut [u8],
    entry_bytes: &mut u64,
    total_bytes: &mut u64,
    crc: &mut Crc,
    compressed_size: Option<u64>,
) -> Result<(), JavaRuntimeError> {
    loop {
        let n = src
            .read(buf)
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
        if n == 0 {
            break;
        }
        *entry_bytes = entry_bytes.saturating_add(n as u64);
        *total_bytes = total_bytes.saturating_add(n as u64);
        if *entry_bytes > MAX_JRE_ZIP_ENTRY_BYTES || *total_bytes > MAX_JRE_ZIP_TOTAL_BYTES {
            return Err(JavaRuntimeError::ExtractFailed(
                "ZIP extraction exceeded safety size limit".into(),
            ));
        }
        if let Some(comp) = compressed_size {
            check_compression_ratio(*entry_bytes, comp)?;
        }
        crc.update(&buf[..n]);
        dst.write_all(&buf[..n])
            .map_err(|e| JavaRuntimeError::ExtractFailed(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = Crc::new();
        crc.update(data);
        crc.sum()
    }

    struct ZipEntrySpec<'a> {
        name: &'a str,
        payload: &'a [u8],
        method: u16,
        flags: u16,
        external_attr: u32,
        crc_override: Option<u32>,
        uncomp_override: Option<u32>,
        comp_override: Option<u32>,
        data_descriptor: bool,
        dd_with_sig: bool,
        extra: &'a [u8],
    }

    impl<'a> ZipEntrySpec<'a> {
        fn stored(name: &'a str, payload: &'a [u8]) -> Self {
            Self {
                name,
                payload,
                method: 0,
                flags: 0,
                external_attr: 0,
                crc_override: None,
                uncomp_override: None,
                comp_override: None,
                data_descriptor: false,
                dd_with_sig: true,
                extra: &[],
            }
        }

        fn deflated(name: &'a str, payload: &'a [u8]) -> Self {
            Self {
                name,
                payload,
                method: 8,
                flags: 0,
                external_attr: 0,
                crc_override: None,
                uncomp_override: None,
                comp_override: None,
                data_descriptor: false,
                dd_with_sig: true,
                extra: &[],
            }
        }
    }

    fn build_custom_zip(entries: &[ZipEntrySpec<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for spec in entries {
            let local_offset = out.len() as u32;
            let name_bytes = spec.name.as_bytes();
            let comp_data = if spec.method == 8 {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
                enc.write_all(spec.payload).unwrap();
                enc.finish().unwrap()
            } else {
                spec.payload.to_vec()
            };
            let crc = spec.crc_override.unwrap_or_else(|| crc32(spec.payload));
            let comp_len = spec.comp_override.unwrap_or(comp_data.len() as u32);
            let uncomp_len = spec.uncomp_override.unwrap_or(spec.payload.len() as u32);
            let flags = if spec.data_descriptor {
                spec.flags | ZIP_FLAG_DATA_DESCRIPTOR
            } else {
                spec.flags
            };
            let (lfh_crc, lfh_comp, lfh_uncomp) = if spec.data_descriptor {
                (0, 0, 0)
            } else {
                (crc, comp_len, uncomp_len)
            };

            // Local file header
            out.extend_from_slice(&ZIP_LFH_SIG);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&spec.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&lfh_crc.to_le_bytes());
            out.extend_from_slice(&lfh_comp.to_le_bytes());
            out.extend_from_slice(&lfh_uncomp.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&(spec.extra.len() as u16).to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(spec.extra);
            out.extend_from_slice(&comp_data);
            if spec.data_descriptor {
                if spec.dd_with_sig {
                    out.extend_from_slice(&ZIP_DD_SIG);
                }
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&comp_len.to_le_bytes());
                out.extend_from_slice(&uncomp_len.to_le_bytes());
            }

            // Central directory header
            cd.extend_from_slice(&ZIP_CD_SIG);
            cd.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // Unix
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&spec.method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&uncomp_len.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&(spec.extra.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&spec.external_attr.to_le_bytes());
            cd.extend_from_slice(&local_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
            cd.extend_from_slice(spec.extra);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&ZIP_EOCD_SIG);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "outpost_zip_audit_{tag}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn file_backed_streaming_extract_strips_root_and_verifies_crc() {
        let base = temp_test_dir("valid");
        let zip_path = base.join("sample.zip");
        let dest = base.join("out");

        let mut dd = ZipEntrySpec::deflated("jdk-21/bin/tool.txt", b"hello deflate dd");
        dd.data_descriptor = true;
        dd.dd_with_sig = true;

        let mut dd_nosig = ZipEntrySpec::stored("jdk-21/lib/nosig.txt", b"hello stored dd");
        dd_nosig.data_descriptor = true;
        dd_nosig.dd_with_sig = false;

        let valid = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/bin/", b""),
            ZipEntrySpec::stored("jdk-21/bin/hello.txt", b"ok"),
            dd,
            dd_nosig,
        ]);
        std::fs::write(&zip_path, &valid).unwrap();
        extract_zip_file_strip_root(&zip_path, &dest).expect("valid extraction");
        assert_eq!(std::fs::read(dest.join("bin/hello.txt")).unwrap(), b"ok");
        assert_eq!(
            std::fs::read(dest.join("bin/tool.txt")).unwrap(),
            b"hello deflate dd"
        );
        assert_eq!(
            std::fs::read(dest.join("lib/nosig.txt")).unwrap(),
            b"hello stored dd"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_malformed_eocd_cd_bounds_and_zip64() {
        let base = temp_test_dir("eocd");
        let valid = build_custom_zip(&[ZipEntrySpec::stored("jdk-21/a.txt", b"ok")]);

        // Trailing garbage after EOCD
        let mut trailing = valid.clone();
        trailing.extend_from_slice(b"junk");
        assert!(extract_zip_strip_root(&trailing, &base.join("t1")).is_err());

        // Fake EOCD embedded in comment does not match comment_len
        let mut fake_comment = valid.clone();
        let eocd_idx = fake_comment.len() - 22;
        fake_comment[eocd_idx + 20..eocd_idx + 22].copy_from_slice(&0u16.to_le_bytes());
        fake_comment.extend_from_slice(&ZIP_EOCD_SIG);
        fake_comment.extend_from_slice(&[0u8; 18]);
        assert!(extract_zip_strip_root(&fake_comment, &base.join("t2")).is_err());

        // Out-of-range CD offset
        let mut bad_off = valid.clone();
        let eocd_idx = bad_off.len() - 22;
        bad_off[eocd_idx + 16..eocd_idx + 20].copy_from_slice(&9999u32.to_le_bytes());
        assert!(extract_zip_strip_root(&bad_off, &base.join("t3")).is_err());

        // Inconsistent CD size
        let mut bad_size = valid.clone();
        let eocd_idx = bad_size.len() - 22;
        bad_size[eocd_idx + 12..eocd_idx + 16].copy_from_slice(&1u32.to_le_bytes());
        assert!(extract_zip_strip_root(&bad_size, &base.join("t4")).is_err());

        // ZIP64 sentinel in EOCD
        let mut z64 = valid.clone();
        let eocd_idx = z64.len() - 22;
        z64[eocd_idx + 10..eocd_idx + 12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(extract_zip_strip_root(&z64, &base.join("t5")).is_err());

        // ZIP64 extra field (0x0001)
        let z64_extra = [0x01, 0x00, 0x00, 0x00];
        let mut z64_spec = ZipEntrySpec::stored("jdk-21/a.txt", b"ok");
        z64_spec.extra = &z64_extra;
        let z64_zip = build_custom_zip(&[z64_spec]);
        assert!(extract_zip_strip_root(&z64_zip, &base.join("t6")).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_duplicates_case_collisions_and_file_dir_conflicts() {
        let base = temp_test_dir("collisions");

        // Exact duplicate
        let dup = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/a.txt", b"1"),
            ZipEntrySpec::stored("jdk-21/a.txt", b"2"),
        ]);
        assert!(extract_zip_strip_root(&dup, &base.join("c1")).is_err());

        // Case-insensitive duplicate (Windows collision)
        let case_dup = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/bin/Java.exe", b"1"),
            ZipEntrySpec::stored("jdk-21/bin/java.exe", b"2"),
        ]);
        assert!(extract_zip_strip_root(&case_dup, &base.join("c2")).is_err());

        // File/directory collision (dir entry then file)
        let dir_file = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/bin/", b""),
            ZipEntrySpec::stored("jdk-21/bin", b"conflict"),
        ]);
        assert!(extract_zip_strip_root(&dir_file, &base.join("c3")).is_err());

        // File/directory collision (file then child file under same path)
        let file_child = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/bin", b"file"),
            ZipEntrySpec::stored("jdk-21/bin/java.exe", b"child"),
        ]);
        assert!(extract_zip_strip_root(&file_child, &base.join("c4")).is_err());

        // Ensure failed extraction did not create partial output dirs
        assert!(!base.join("c1").exists());
        assert!(!base.join("c2").exists());
        assert!(!base.join("c3").exists());
        assert!(!base.join("c4").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_unsafe_paths_symlinks_and_special_files() {
        let base = temp_test_dir("paths");

        for bad in [
            "../evil.txt",
            r"..\evil.txt",
            "jdk-21/../../evil.txt",
            "jdk-21/../../evil/",
            r"C:\Windows\evil.dll",
            r"\\server\share\evil.dll",
            "jdk-21/file.txt:ads",
            "jdk-21/CON .txt",
            "jdk-21/foo.",
            "jdk-21/bar ",
            "jdk-21/NUL",
            "jdk-21/./a.txt",
            "jdk-21/bad\x01name",
        ] {
            let z = build_custom_zip(&[ZipEntrySpec::stored(bad, b"x")]);
            assert!(
                extract_zip_strip_root(&z, &base.join("bad")).is_err(),
                "expected rejection for path: {bad}"
            );
        }

        // Symlink entry rejected
        let mut sym = ZipEntrySpec::stored("jdk-21/link", b"/etc/passwd");
        sym.external_attr = 0o120777u32 << 16;
        assert!(extract_zip_strip_root(&build_custom_zip(&[sym]), &base.join("sym")).is_err());

        // FIFO special file rejected
        let mut fifo = ZipEntrySpec::stored("jdk-21/pipe", b"");
        fifo.external_attr = 0o010644u32 << 16;
        assert!(extract_zip_strip_root(&build_custom_zip(&[fifo]), &base.join("fifo")).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_bad_crc_truncation_unsupported_method_flags_and_ratio() {
        let base = temp_test_dir("integrity");

        // Bad CRC-32
        let mut bad_crc = ZipEntrySpec::stored("jdk-21/a.txt", b"hello");
        bad_crc.crc_override = Some(0xDEAD_BEEF);
        let dest_crc = base.join("crc");
        assert!(extract_zip_strip_root(&build_custom_zip(&[bad_crc]), &dest_crc).is_err());
        assert!(
            !dest_crc.exists(),
            "failed extraction must clean up dest_dir"
        );

        // Unsupported compression method (e.g. bzip2 = 12)
        let mut bad_method = ZipEntrySpec::stored("jdk-21/a.txt", b"hello");
        bad_method.method = 12;
        assert!(
            extract_zip_strip_root(&build_custom_zip(&[bad_method]), &base.join("m12")).is_err()
        );

        // Encrypted flag (bit 0) rejected
        let mut enc = ZipEntrySpec::stored("jdk-21/a.txt", b"hello");
        enc.flags = 1;
        assert!(extract_zip_strip_root(&build_custom_zip(&[enc]), &base.join("enc")).is_err());

        // Truncated deflate stream
        let mut trunc = build_custom_zip(&[ZipEntrySpec::deflated(
            "jdk-21/a.txt",
            b"some compressible text some compressible text some compressible text",
        )]);
        // Shrink payload by corrupting a deflate byte
        if let Some(b) = trunc.get_mut(46) {
            *b ^= 0xFF;
        }
        assert!(extract_zip_strip_root(&trunc, &base.join("trunc")).is_err());

        // Mismatched data descriptor CRC
        let mut bad_dd = ZipEntrySpec::stored("jdk-21/a.txt", b"hello");
        bad_dd.data_descriptor = true;
        let mut bad_dd_zip = build_custom_zip(&[bad_dd]);
        // Corrupt the signatured data descriptor CRC right after payload "hello"
        let dd_sig_pos = bad_dd_zip
            .windows(4)
            .position(|w| w == ZIP_DD_SIG)
            .expect("dd sig");
        bad_dd_zip[dd_sig_pos + 4] ^= 0x01;
        assert!(extract_zip_strip_root(&bad_dd_zip, &base.join("dd")).is_err());

        // Compression-ratio guard unit checks (no huge fixture needed)
        assert!(check_compression_ratio(1024 * 1024, 1).is_ok()); // at 1 MiB threshold
        assert!(check_compression_ratio(1024 * 1024 + 1, 0).is_err()); // zero compressed size
        assert!(check_compression_ratio(2 * 1024 * 1024, 100).is_err()); // 20971:1
        assert!(check_compression_ratio(2 * 1024 * 1024, 20 * 1024).is_ok()); // 100:1

        // Oversized single entry declared in CD
        let mut huge = ZipEntrySpec::stored("jdk-21/huge.bin", b"tiny");
        huge.method = 8;
        huge.uncomp_override = Some((MAX_JRE_ZIP_ENTRY_BYTES + 1) as u32);
        assert!(extract_zip_strip_root(&build_custom_zip(&[huge]), &base.join("huge")).is_err());

        // Aggregate total size limit exceeded across multiple entries
        let mut agg1 = ZipEntrySpec::stored("jdk-21/p1.bin", b"a");
        agg1.method = 8;
        agg1.uncomp_override = Some(MAX_JRE_ZIP_ENTRY_BYTES as u32);
        let mut agg2 = ZipEntrySpec::stored("jdk-21/p2.bin", b"b");
        agg2.method = 8;
        agg2.uncomp_override = Some(MAX_JRE_ZIP_ENTRY_BYTES as u32);
        let mut agg3 = ZipEntrySpec::stored("jdk-21/p3.bin", b"c");
        agg3.method = 8;
        agg3.uncomp_override = Some(1024);
        assert!(
            extract_zip_strip_root(&build_custom_zip(&[agg1, agg2, agg3]), &base.join("agg"))
                .is_err()
        );

        // Overlapping local-file regions (two CD entries pointing to offset 0)
        let mut overlap = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/a.txt", b"hello"),
            ZipEntrySpec::stored("jdk-21/b.txt", b"hello"),
        ]);
        // Find second CD header and overwrite its local_offset to 0
        let first_cd = overlap
            .windows(4)
            .position(|w| w == ZIP_CD_SIG)
            .expect("first cd");
        let second_cd = overlap[first_cd + 4..]
            .windows(4)
            .position(|w| w == ZIP_CD_SIG)
            .expect("second cd")
            + first_cd
            + 4;
        overlap[second_cd + 42..second_cd + 46].copy_from_slice(&0u32.to_le_bytes());
        assert!(extract_zip_strip_root(&overlap, &base.join("overlap")).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_deflate_trailing_bytes_and_cleans_preexisting_dest_on_error() {
        let base = temp_test_dir("trailing_and_cleanup");

        // Build a valid deflated ZIP, then append 4 trailing garbage bytes inside the payload
        // and bump comp_size in both LFH and CD so the archive structure itself is consistent.
        let payload = b"deflate trailing bytes test payload";
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(payload).unwrap();
        let mut comp_with_trailing = enc.finish().unwrap();
        comp_with_trailing.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);

        let crc = crc32(payload);
        let name = b"jdk-21/bin/data.txt";
        let comp_len = comp_with_trailing.len() as u32;
        let uncomp_len = payload.len() as u32;
        let mut out = Vec::new();
        let mut cd = Vec::new();

        // LFH
        out.extend_from_slice(&ZIP_LFH_SIG);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&comp_with_trailing);

        // CD
        cd.extend_from_slice(&ZIP_CD_SIG);
        cd.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&8u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&comp_len.to_le_bytes());
        cd.extend_from_slice(&uncomp_len.to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(name);

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&ZIP_EOCD_SIG);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        let dest_trailing = base.join("trailing");
        assert!(
            extract_zip_strip_root(&out, &dest_trailing).is_err(),
            "trailing bytes inside compressed deflate stream must be rejected"
        );
        assert!(!dest_trailing.exists());

        // Pre-existing dest_dir: first valid entry extracted, second fails CRC ->
        // first extracted file MUST be cleaned up, while pre-existing unrelated file stays.
        let pre = base.join("preexisting");
        std::fs::create_dir_all(&pre).unwrap();
        let sentinel = pre.join("keep.txt");
        std::fs::write(&sentinel, b"stay").unwrap();

        let mut bad_second = ZipEntrySpec::stored("jdk-21/second.txt", b"bad");
        bad_second.crc_override = Some(0x1234_5678);
        let partial = build_custom_zip(&[
            ZipEntrySpec::stored("jdk-21/first.txt", b"good"),
            bad_second,
        ]);
        assert!(extract_zip_strip_root(&partial, &pre).is_err());
        assert!(!pre.join("first.txt").exists());
        assert!(!pre.join("second.txt").exists());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"stay");

        // Empty valid ZIP archive succeeds cleanly
        let empty = build_custom_zip(&[]);
        assert!(extract_zip_strip_root(&empty, &base.join("empty")).is_ok());

        // Numeric backup timestamp recovery: "1000" must beat "999" (lexicographic bug check)
        let managed = base.join("managed");
        let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
        let b999 = managed.join(".backup-temurin-21-999").join("bin");
        let b1000 = managed.join(".backup-temurin-21-1000").join("bin");
        std::fs::create_dir_all(&b999).unwrap();
        std::fs::create_dir_all(&b1000).unwrap();
        std::fs::write(b999.join(exe_name), b"old-999").unwrap();
        std::fs::write(b1000.join(exe_name), b"new-1000").unwrap();
        assert_eq!(recover_interrupted_runtime_backups(&managed), 1);
        assert_eq!(
            std::fs::read(managed.join("temurin-21").join("bin").join(exe_name)).unwrap(),
            b"new-1000"
        );
        // Ambiguous older backup preserved
        assert!(managed.join(".backup-temurin-21-999").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn handles_unsigned_dd_with_sig_crc_and_multibuffer_deflate() {
        let base = temp_test_dir("dd_sig_crc_and_multibuf");

        // 1. Unsigned 12-byte data descriptor whose declared CRC equals ZIP_DD_SIG (0x08074b50).
        // We craft a tiny payload whose CRC-32 we override only after finding a real CRC collision,
        // or directly test a 4-byte suffix that yields CRC-32 == 0x08074b50.
        let target_crc = u32::from_le_bytes(ZIP_DD_SIG);
        let mut msg = vec![b'x'; 4];
        // Simple deterministic brute-force over 4-byte CRC preimage? Even faster: invert standard CRC-32!
        // Standard IEEE CRC-32 is bijective over any 4-byte block; use a small known helper via GF(2) table.
        // Instead, just test both the parser disambiguation with exact matching crc via flate2?
        // Actually we can find a 1-byte->4-byte CRC collision in <0.1ms by computing the 4-byte patch.
        // Simpler: test with a real 4-byte payload that has CRC == 0x08074b50: compute it right here.
        let mut found = None;
        for b0 in 0u8..=255 {
            // Standard CRC-32 inversion isn't needed if we just verify the parser accepts an unsigned
            // descriptor whose bytes[0..4] == ZIP_DD_SIG by constructing the exact 4-byte inverse.
            let _ = b0;
            break;
        }
        // Compute exact 4-byte suffix whose CRC-32 equals target_crc using bit-by-bit reverse CRC.
        {
            const POLY_REV: u32 = 0xEDB8_8320;
            let mut reg = !target_crc;
            for _ in 0..32 {
                if (reg & 0x8000_0000) != 0 {
                    reg = (reg << 1) ^ (POLY_REV << 1 | 1);
                } else {
                    reg <<= 1;
                }
            }
            let patch = (reg ^ 0xFFFF_FFFF).to_le_bytes();
            msg = patch.to_vec();
            if crc32(&msg) == target_crc {
                found = Some(msg.clone());
            }
        }
        let dd_payload = found.expect("reverse CRC-32 produces exact ZIP_DD_SIG collision");
        assert_eq!(crc32(&dd_payload), target_crc);

        let mut dd_spec = ZipEntrySpec::stored("jdk-21/dd_collide.bin", &dd_payload);
        dd_spec.data_descriptor = true;
        dd_spec.dd_with_sig = false;

        // 2. Large multi-buffer Deflate payload (256 KiB -> >3x 64 KiB stream buf, >32x 8 KiB BufReader)
        let large_payload: Vec<u8> = (0..(256 * 1024))
            .map(|i| ((i * 31 + (i >> 8) * 17) & 0xFF) as u8)
            .collect();
        let large_spec = ZipEntrySpec::deflated("jdk-21/bin/large.bin", &large_payload);

        let zip = build_custom_zip(&[dd_spec, large_spec]);
        let dest = base.join("out");
        extract_zip_strip_root(&zip, &dest).expect("extract unsigned DD collision + large deflate");
        assert_eq!(
            std::fs::read(dest.join("dd_collide.bin")).unwrap(),
            dd_payload
        );
        assert_eq!(
            std::fs::read(dest.join("bin/large.bin")).unwrap(),
            large_payload
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[ignore = "requires real Adoptium ZIP archives in OUTPOST_AUDIT_ADOPTIUM_DIR"]
    fn real_adoptium_archives_extract_and_probe_opt_in() {
        let dir = PathBuf::from(
            std::env::var("OUTPOST_AUDIT_ADOPTIUM_DIR").expect("set OUTPOST_AUDIT_ADOPTIUM_DIR"),
        );
        let base = temp_test_dir("real_adoptium");
        let managed = base.join("managed");
        std::fs::create_dir_all(&managed).unwrap();
        let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };

        for (file_name, expected_major) in [("temurin21.zip", 21u32), ("temurin25.zip", 25u32)] {
            let zip_path = dir.join(file_name);
            let staging = managed.join(format!(".staging-temurin-{expected_major}"));
            let install = managed.join(format!("temurin-{expected_major}"));
            let backup = managed.join(format!(".backup-temurin-{expected_major}"));

            let t0 = std::time::Instant::now();
            extract_zip_file_strip_root(&zip_path, &staging)
                .unwrap_or_else(|e| panic!("{file_name} extraction failed: {e}"));
            let elapsed = t0.elapsed();

            let staged_exe = staging.join("bin").join(exe_name);
            let probed = probe_java_executable(&staged_exe)
                .unwrap_or_else(|e| panic!("{file_name} probe failed: {e}"));
            assert_eq!(probed.major_version, expected_major);
            assert!(
                staged_exe.with_file_name("java.exe").is_file() || !cfg!(windows),
                "{file_name} missing java.exe"
            );

            // Also test java.exe -version execution explicitly on Windows
            if cfg!(windows) {
                let ver_out = Command::new(staging.join("bin").join("java.exe"))
                    .arg("-version")
                    .output()
                    .expect("run java.exe -version");
                assert!(ver_out.status.success());
            }

            // Full staged replacement transaction
            replace_managed_runtime_dir_safely(&staging, &install, &backup)
                .expect("replace managed runtime dir");
            assert!(install.join("bin").join(exe_name).is_file());
            assert!(!staging.exists());
            assert!(!backup.exists());

            // Verify replacement over an existing runtime works too
            let staging2 = managed.join(format!(".staging-temurin-{expected_major}-2"));
            let backup2 = managed.join(format!(".backup-temurin-{expected_major}-2"));
            extract_zip_file_strip_root(&zip_path, &staging2).expect("second extract");
            replace_managed_runtime_dir_safely(&staging2, &install, &backup2)
                .expect("replace existing runtime dir");
            assert!(install.join("bin").join(exe_name).is_file());
            assert!(!backup2.exists());

            println!(
                "REAL_ADOPTIUM_OK {file_name}: major={} vendor={} arch={} extract_ms={}",
                probed.major_version,
                probed.vendor,
                probed.arch,
                elapsed.as_millis()
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn format_display_path_handles_drive_extended_unc_and_device_paths() {
        assert_eq!(
            format_display_path(Path::new(r"C:\Program Files\Java\bin\javaw.exe")),
            r"C:\Program Files\Java\bin\javaw.exe"
        );
        assert_eq!(
            format_display_path(Path::new(r"\\?\C:\Users\Test\temurin-21\bin\javaw.exe")),
            r"C:\Users\Test\temurin-21\bin\javaw.exe"
        );
        assert_eq!(
            format_display_path(Path::new(r"\\?\UNC\server\share\java\bin\java.exe")),
            r"\\server\share\java\bin\java.exe"
        );
        assert_eq!(
            format_display_path(Path::new(r"\\.\pipe\something")),
            r"\\.\pipe\something"
        );
        assert_eq!(
            format_display_path(Path::new(r"\\?\GLOBALROOT\Device\Harddisk0\Partition1")),
            r"\\?\GLOBALROOT\Device\Harddisk0\Partition1"
        );
    }

    #[test]
    fn runtime_dedup_key_merges_java_and_javaw_but_separates_homes() {
        let a_javaw = Path::new(r"C:\runtimes\temurin-21\bin\javaw.exe");
        let a_java = Path::new(r"C:\runtimes\temurin-21\bin\java.exe");
        let b_javaw = Path::new(r"C:\runtimes\other-temurin-21\bin\javaw.exe");
        assert_eq!(runtime_dedup_key(a_javaw), runtime_dedup_key(a_java));
        assert_ne!(runtime_dedup_key(a_javaw), runtime_dedup_key(b_javaw));
        if cfg!(windows) {
            let a_upper = Path::new(r"c:\RUNTIMES\TEMURIN-21\BIN\JAVA.EXE");
            assert_eq!(runtime_dedup_key(a_javaw), runtime_dedup_key(a_upper));
        }
    }
}
