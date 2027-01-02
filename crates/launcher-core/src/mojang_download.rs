//! Atomic, SHA-1 verified official Minecraft: Java Edition file installer.

use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use flate2::read::DeflateDecoder;
use sha1::{Digest, Sha1};
use thiserror::Error;

use crate::minecraft::{
    current_os_arch, current_os_name, evaluate_rules, maven_coord_to_path, validate_official_url,
    validate_safe_relative_path, AssetIndex, MinecraftMetaError, VersionManifest, VersionMetadata,
    MOJANG_RESOURCES_BASE_URL, MOJANG_VERSION_MANIFEST_V2_URL,
};

const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_ASSET_FILE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum InstallerError {
    #[error("metadata error: {0}")]
    Meta(#[from] MinecraftMetaError),
    #[error("network error: {0}")]
    Network(String),
    #[error("SHA-1 hash mismatch for {path}: expected {expected}, got {actual}")]
    HashMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("installation I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP native extraction error: {0}")]
    Zip(String),
    #[error("installation cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, Default)]
pub struct InstallProgress {
    pub stage: String,
    pub completed_files: usize,
    pub total_files: usize,
    pub bytes_downloaded: u64,
}

#[derive(Debug, Clone)]
pub struct InstalledVersionPaths {
    pub root_dir: PathBuf,
    pub version_id: String,
    pub version_json: PathBuf,
    pub client_jar: PathBuf,
    pub libraries_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub classpath: Vec<PathBuf>,
}

pub fn sha1_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Safely removes only version-specific files (`versions/<version_id>/`),
/// preserving shared `libraries/` and `assets/` used by other installations.
pub fn delete_version_files_safely(mc_root: &Path, version_id: &str) -> Result<(), InstallerError> {
    let clean = validate_safe_relative_path(version_id)?;
    let ver_dir = mc_root.join("versions").join(clean);
    if ver_dir.exists() {
        std::fs::remove_dir_all(&ver_dir)?;
    }
    Ok(())
}

/// Returns the local cache path for the Mojang version manifest inside `mc_root`.
pub fn cached_manifest_path(mc_root: &Path) -> PathBuf {
    mc_root.join("versions").join("version_manifest_v2.json")
}

/// Persists a validated Mojang version manifest to local disk for offline browsing.
pub fn save_cached_manifest(
    mc_root: &Path,
    manifest: &VersionManifest,
) -> Result<(), InstallerError> {
    let json = serde_json::to_vec(manifest)
        .map_err(|e| InstallerError::Meta(MinecraftMetaError::MalformedJson(e.to_string())))?;
    write_bytes_atomic(&cached_manifest_path(mc_root), &json)
}

/// Loads and validates a locally cached Mojang version manifest without network access.
pub fn load_cached_manifest(mc_root: &Path) -> Option<VersionManifest> {
    let raw = std::fs::read_to_string(cached_manifest_path(mc_root)).ok()?;
    VersionManifest::parse_json(&raw).ok()
}

/// Summary of a Minecraft version discovered locally under `<mc_root>/versions/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInstalledVersion {
    pub id: String,
    pub version_json: PathBuf,
    pub client_jar: PathBuf,
    pub has_client_jar: bool,
    pub required_java_major: Option<u32>,
}

/// Discovers authentic locally installed Minecraft versions under `<mc_root>/versions/`.
/// Never fabricates version IDs and works completely offline.
pub fn discover_installed_versions(mc_root: &Path) -> Vec<LocalInstalledVersion> {
    let versions_dir = mc_root.join("versions");
    let Ok(entries) = std::fs::read_dir(&versions_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if validate_safe_relative_path(id).is_err() {
            continue;
        }
        let json_path = path.join(format!("{id}.json"));
        if !json_path.is_file() {
            continue;
        }
        let client_jar = path.join(format!("{id}.jar"));
        let has_client_jar = client_jar.is_file();
        let required_java_major = std::fs::read_to_string(&json_path)
            .ok()
            .and_then(|raw| VersionMetadata::parse_json(&raw).ok())
            .map(|m| m.required_java_major());
        found.push(LocalInstalledVersion {
            id: id.to_owned(),
            version_json: json_path,
            client_jar,
            has_client_jar,
            required_java_major,
        });
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

/// Offline integrity inspection report for a single installed Minecraft version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInstallationReport {
    pub version_id: String,
    pub version_json_present: bool,
    pub client_jar_present: bool,
    pub asset_index_present: bool,
    pub missing_libraries: Vec<PathBuf>,
    pub missing_assets: usize,
    pub required_java_major: Option<u32>,
}

impl LocalInstallationReport {
    pub fn is_complete_offline(&self) -> bool {
        self.version_json_present
            && self.client_jar_present
            && self.asset_index_present
            && self.missing_libraries.is_empty()
            && self.missing_assets == 0
    }

    pub fn summary(&self) -> String {
        if self.is_complete_offline() {
            format!("{} is complete and ready offline.", self.version_id)
        } else {
            let mut issues = Vec::new();
            if !self.version_json_present {
                issues.push("missing version JSON".to_owned());
            }
            if !self.client_jar_present {
                issues.push("missing client JAR".to_owned());
            }
            if !self.missing_libraries.is_empty() {
                issues.push(format!(
                    "{} missing library file(s)",
                    self.missing_libraries.len()
                ));
            }
            if !self.asset_index_present {
                issues.push("missing asset index".to_owned());
            } else if self.missing_assets > 0 {
                issues.push(format!("{} missing asset object(s)", self.missing_assets));
            }
            format!("{} incomplete: {}", self.version_id, issues.join(", "))
        }
    }
}

/// Resolves classpath and version metadata strictly from local disk without network access.
pub fn build_local_installed_paths(
    mc_root: &Path,
    version_id: &str,
) -> Result<(VersionMetadata, InstalledVersionPaths), InstallerError> {
    let clean = validate_safe_relative_path(version_id)?;
    let version_dir = mc_root.join("versions").join(clean);
    let version_json = version_dir.join(format!("{version_id}.json"));
    let client_jar = version_dir.join(format!("{version_id}.jar"));
    let natives_dir = version_dir.join("natives");
    let libraries_dir = mc_root.join("libraries");
    let assets_dir = mc_root.join("assets");

    let meta_raw = std::fs::read_to_string(&version_json)?;
    let meta = VersionMetadata::parse_json(&meta_raw)?;

    let os_name = current_os_name();
    let os_arch = current_os_arch();
    let features = HashSet::new();
    let mut classpath = Vec::new();

    for lib in &meta.libraries {
        if !evaluate_rules(lib.rules.as_deref(), os_name, os_arch, &features) {
            continue;
        }
        if let Some(ref dl) = lib.downloads {
            if let Some(ref art) = dl.artifact {
                let rel = match &art.path {
                    Some(p) => validate_safe_relative_path(p)?,
                    None => maven_coord_to_path(&lib.name)?,
                };
                classpath.push(libraries_dir.join(rel));
            }
        }
    }
    classpath.push(client_jar.clone());

    Ok((
        meta,
        InstalledVersionPaths {
            root_dir: mc_root.to_path_buf(),
            version_id: version_id.to_owned(),
            version_json,
            client_jar,
            libraries_dir,
            natives_dir,
            assets_dir,
            classpath,
        },
    ))
}

/// Inspects a local Minecraft installation offline without downloading or deleting files.
pub fn inspect_local_installation(mc_root: &Path, version_id: &str) -> LocalInstallationReport {
    let Ok(clean) = validate_safe_relative_path(version_id) else {
        return LocalInstallationReport {
            version_id: version_id.to_owned(),
            version_json_present: false,
            client_jar_present: false,
            asset_index_present: false,
            missing_libraries: Vec::new(),
            missing_assets: 0,
            required_java_major: None,
        };
    };
    let version_dir = mc_root.join("versions").join(clean);
    let version_json = version_dir.join(format!("{version_id}.json"));
    let client_jar = version_dir.join(format!("{version_id}.jar"));
    let client_jar_present = client_jar.is_file();

    let Ok((meta, paths)) = build_local_installed_paths(mc_root, version_id) else {
        return LocalInstallationReport {
            version_id: version_id.to_owned(),
            version_json_present: version_json.is_file(),
            client_jar_present,
            asset_index_present: false,
            missing_libraries: Vec::new(),
            missing_assets: 0,
            required_java_major: None,
        };
    };

    let missing_libraries = paths
        .classpath
        .iter()
        .filter(|p| *p != &client_jar && !p.is_file())
        .cloned()
        .collect();

    let asset_index_path = paths
        .assets_dir
        .join("indexes")
        .join(format!("{}.json", meta.asset_index.id));
    let (asset_index_present, missing_assets) = match std::fs::read_to_string(&asset_index_path)
        .ok()
        .and_then(|raw| AssetIndex::parse_json(&raw).ok())
    {
        Some(idx) => {
            let missing = idx
                .objects
                .values()
                .filter(|obj| {
                    if obj.hash.len() < 2 {
                        return true;
                    }
                    let p = paths
                        .assets_dir
                        .join("objects")
                        .join(&obj.hash[..2])
                        .join(&obj.hash);
                    !p.is_file()
                })
                .count();
            (true, missing)
        }
        None => (false, 0),
    };

    LocalInstallationReport {
        version_id: version_id.to_owned(),
        version_json_present: true,
        client_jar_present,
        asset_index_present,
        missing_libraries,
        missing_assets,
        required_java_major: Some(meta.required_java_major()),
    }
}

pub fn verify_file_sha1(path: &Path, expected_sha1: &str) -> Result<bool, InstallerError> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Ok(false);
    };
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    Ok(actual.eq_ignore_ascii_case(expected_sha1))
}

pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("part");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn build_http_client() -> Result<reqwest::Client, InstallerError> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("OUTPOST-Launcher/1.0")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            let url = attempt.url();
            if url.scheme() != "https" {
                return attempt.error("refusing non-HTTPS redirect");
            }
            if validate_official_url(url.as_str()).is_err() {
                return attempt.error("refusing redirect to untrusted host");
            }
            attempt.follow()
        }))
        .build()
        .map_err(|e| InstallerError::Network(e.to_string()))
}

pub async fn fetch_version_manifest(
    client: &reqwest::Client,
) -> Result<VersionManifest, InstallerError> {
    validate_official_url(MOJANG_VERSION_MANIFEST_V2_URL)?;
    let resp = client
        .get(MOJANG_VERSION_MANIFEST_V2_URL)
        .send()
        .await
        .map_err(|e| InstallerError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(InstallerError::Network(format!(
            "manifest HTTP {}",
            resp.status()
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| InstallerError::Network(e.to_string()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(InstallerError::Network(
            "version manifest exceeded size cap".into(),
        ));
    }
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|e| InstallerError::Meta(MinecraftMetaError::MalformedJson(e.to_string())))?;
    Ok(VersionManifest::parse_json(&text)?)
}

pub async fn download_verified_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha1: Option<&str>,
    cancel: &AtomicBool,
) -> Result<u64, InstallerError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(InstallerError::Cancelled);
    }
    validate_official_url(url)?;
    if let Some(sha1) = expected_sha1 {
        if verify_file_sha1(dest, sha1)? {
            let len = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
            return Ok(len);
        }
    } else if dest.is_file() {
        let len = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        return Ok(len);
    }

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| InstallerError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(InstallerError::Network(format!(
            "HTTP {} downloading {}",
            resp.status(),
            url
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| InstallerError::Network(e.to_string()))?;
    if bytes.len() > MAX_ASSET_FILE_BYTES {
        return Err(InstallerError::Network(
            "downloaded file exceeded size cap".into(),
        ));
    }
    if let Some(expected) = expected_sha1 {
        let actual = sha1_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(InstallerError::HashMismatch {
                path: dest.display().to_string(),
                expected: expected.to_owned(),
                actual,
            });
        }
    }
    write_bytes_atomic(dest, &bytes)?;
    Ok(bytes.len() as u64)
}

/// Resolves the required classpath and downloads/verifies all files for `version_id`.
pub async fn install_minecraft_version<F>(
    client: &reqwest::Client,
    manifest: &VersionManifest,
    version_id: &str,
    mc_root: &Path,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<(VersionMetadata, InstalledVersionPaths), InstallerError>
where
    F: FnMut(InstallProgress),
{
    let summary = manifest
        .find(version_id)
        .ok_or_else(|| MinecraftMetaError::VersionNotFound(version_id.to_owned()))?;

    let version_dir = mc_root
        .join("versions")
        .join(validate_safe_relative_path(version_id)?);
    let version_json_path = version_dir.join(format!("{version_id}.json"));
    let client_jar_path = version_dir.join(format!("{version_id}.jar"));
    let natives_dir = version_dir.join("natives");
    let libraries_dir = mc_root.join("libraries");
    let assets_dir = mc_root.join("assets");

    on_progress(InstallProgress {
        stage: format!("Fetching metadata for {version_id}..."),
        ..Default::default()
    });
    download_verified_file(
        client,
        &summary.url,
        &version_json_path,
        summary.sha1.as_deref(),
        &cancel,
    )
    .await?;

    let meta_raw = std::fs::read_to_string(&version_json_path)?;
    let meta = VersionMetadata::parse_json(&meta_raw)?;

    let os_name = current_os_name();
    let os_arch = current_os_arch();
    let features = HashSet::new();

    // Collect libraries & natives
    let mut lib_downloads: Vec<(String, PathBuf, Option<String>, bool)> = Vec::new();
    let mut classpath = Vec::new();
    for lib in &meta.libraries {
        if !evaluate_rules(lib.rules.as_deref(), os_name, os_arch, &features) {
            continue;
        }
        if let Some(ref dl) = lib.downloads {
            if let Some(ref art) = dl.artifact {
                let rel = match &art.path {
                    Some(p) => validate_safe_relative_path(p)?,
                    None => maven_coord_to_path(&lib.name)?,
                };
                let full = libraries_dir.join(&rel);
                classpath.push(full.clone());
                lib_downloads.push((art.url.clone(), full, Some(art.sha1.clone()), false));
            }
            if let (Some(ref natives_map), Some(ref classifiers)) = (&lib.natives, &dl.classifiers)
            {
                if let Some(cls_key) = natives_map.get(os_name) {
                    let resolved_key =
                        cls_key.replace("${arch}", if os_arch == "x86_64" { "64" } else { "32" });
                    if let Some(nat_art) = classifiers.get(&resolved_key) {
                        let rel = match &nat_art.path {
                            Some(p) => validate_safe_relative_path(p)?,
                            None => maven_coord_to_path(&lib.name)?,
                        };
                        let full = libraries_dir.join(&rel);
                        lib_downloads.push((
                            nat_art.url.clone(),
                            full,
                            Some(nat_art.sha1.clone()),
                            true,
                        ));
                    }
                }
            }
        }
    }
    classpath.push(client_jar_path.clone());

    // Download asset index
    let asset_index_path = assets_dir
        .join("indexes")
        .join(format!("{}.json", meta.asset_index.id));
    download_verified_file(
        client,
        &meta.asset_index.url,
        &asset_index_path,
        Some(&meta.asset_index.sha1),
        &cancel,
    )
    .await?;
    let idx_raw = std::fs::read_to_string(&asset_index_path)?;
    let asset_idx = AssetIndex::parse_json(&idx_raw)?;

    let total_files = 1 + lib_downloads.len() + asset_idx.objects.len();
    let mut completed = 0usize;
    let mut bytes_downloaded = 0u64;

    // 1. Client JAR
    on_progress(InstallProgress {
        stage: format!("Downloading Minecraft {version_id} client.jar"),
        completed_files: completed,
        total_files,
        bytes_downloaded,
    });
    bytes_downloaded += download_verified_file(
        client,
        &meta.downloads.client.url,
        &client_jar_path,
        Some(&meta.downloads.client.sha1),
        &cancel,
    )
    .await?;
    completed += 1;

    // 2. Libraries + natives extraction
    for (url, path, sha1, is_native) in &lib_downloads {
        bytes_downloaded +=
            download_verified_file(client, url, path, sha1.as_deref(), &cancel).await?;
        if *is_native {
            extract_native_dlls_from_jar(path, &natives_dir)?;
        }
        completed += 1;
        on_progress(InstallProgress {
            stage: format!("Verifying libraries ({completed}/{total_files})"),
            completed_files: completed,
            total_files,
            bytes_downloaded,
        });
    }

    // 3. Assets
    for obj in asset_idx.objects.values() {
        let prefix = &obj.hash[..2];
        let dest = assets_dir.join("objects").join(prefix).join(&obj.hash);
        let url = format!("{MOJANG_RESOURCES_BASE_URL}/{prefix}/{}", obj.hash);
        bytes_downloaded +=
            download_verified_file(client, &url, &dest, Some(&obj.hash), &cancel).await?;
        completed += 1;
        if completed % 25 == 0 || completed == total_files {
            on_progress(InstallProgress {
                stage: format!("Verifying assets ({completed}/{total_files})"),
                completed_files: completed,
                total_files,
                bytes_downloaded,
            });
        }
    }

    Ok((
        meta,
        InstalledVersionPaths {
            root_dir: mc_root.to_path_buf(),
            version_id: version_id.to_owned(),
            version_json: version_json_path,
            client_jar: client_jar_path,
            libraries_dir,
            natives_dir,
            assets_dir,
            classpath,
        },
    ))
}

/// Minimal, path-traversal-safe ZIP reader extracting native `.dll`/`.so`/`.dylib` files from a JAR.
pub fn extract_native_dlls_from_jar(
    jar_path: &Path,
    natives_dir: &Path,
) -> Result<(), InstallerError> {
    let data = std::fs::read(jar_path)?;
    std::fs::create_dir_all(natives_dir)?;
    let mut pos = 0usize;
    while pos + 30 <= data.len() {
        if &data[pos..pos + 4] != b"PK\x03\x04" {
            break;
        }
        let method = u16::from_le_bytes([data[pos + 8], data[pos + 9]]);
        let comp_size = u32::from_le_bytes([
            data[pos + 18],
            data[pos + 19],
            data[pos + 20],
            data[pos + 21],
        ]) as usize;
        let name_len = u16::from_le_bytes([data[pos + 26], data[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let header_end = pos + 30 + name_len + extra_len;
        if header_end + comp_size > data.len() {
            break;
        }
        let name = String::from_utf8_lossy(&data[pos + 30..pos + 30 + name_len]).to_string();
        let payload = &data[header_end..header_end + comp_size];
        pos = header_end + comp_size;

        if name.starts_with("META-INF/") || name.ends_with('/') {
            continue;
        }
        let is_native = name.ends_with(".dll") || name.ends_with(".so") || name.ends_with(".dylib");
        if !is_native {
            continue;
        }
        let file_name = Path::new(&name)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| InstallerError::Zip(format!("unsafe native entry '{name}'")))?;
        let out_path = natives_dir.join(validate_safe_relative_path(file_name)?);

        let decoded = match method {
            0 => payload.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(Cursor::new(payload));
                let mut out = Vec::new();
                dec.read_to_end(&mut out)
                    .map_err(|e| InstallerError::Zip(e.to_string()))?;
                out
            }
            _ => continue,
        };
        write_bytes_atomic(&out_path, &decoded)?;
    }
    Ok(())
}
