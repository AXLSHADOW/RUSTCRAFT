//! Official Minecraft: Java Edition Version Manifest & Metadata codecs.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MOJANG_VERSION_MANIFEST_V2_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const MOJANG_RESOURCES_BASE_URL: &str = "https://resources.download.minecraft.net";

pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "launchermeta.mojang.com",
    "launcher.mojang.com",
    "libraries.minecraft.net",
    "resources.download.minecraft.net",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MinecraftMetaError {
    #[error("invalid or untrusted download URL: {0}")]
    UntrustedUrl(String),
    #[error("invalid relative path (path traversal rejected): {0}")]
    UnsafePath(String),
    #[error("malformed Mojang metadata JSON: {0}")]
    MalformedJson(String),
    #[error("missing required field in version metadata: {0}")]
    MissingField(String),
    #[error("version not found in manifest: {0}")]
    VersionNotFound(String),
}

pub fn validate_official_url(url: &str) -> Result<(), MinecraftMetaError> {
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(MinecraftMetaError::UntrustedUrl(url.to_owned()));
    };
    let host = rest.split('/').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    if ALLOWED_DOWNLOAD_HOSTS.contains(&host) {
        Ok(())
    } else {
        Err(MinecraftMetaError::UntrustedUrl(url.to_owned()))
    }
}

pub fn validate_safe_relative_path(rel: &str) -> Result<PathBuf, MinecraftMetaError> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') && rel.starts_with('\\') {
        return Err(MinecraftMetaError::UnsafePath(rel.to_owned()));
    }
    let p = Path::new(rel);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(MinecraftMetaError::UnsafePath(rel.to_owned()));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(MinecraftMetaError::UnsafePath(rel.to_owned()));
    }
    Ok(clean)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    Release,
    Snapshot,
    OldBeta,
    OldAlpha,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatestVersions {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionSummary {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: VersionKind,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub release_time: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionManifest {
    pub latest: LatestVersions,
    pub versions: Vec<VersionSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionCategoryFilter {
    All,
    #[default]
    Releases,
    Snapshots,
    OldBeta,
    OldAlpha,
}

impl VersionCategoryFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Versions",
            Self::Releases => "Releases",
            Self::Snapshots => "Snapshots",
            Self::OldBeta => "Old Beta",
            Self::OldAlpha => "Old Alpha",
        }
    }
}

impl VersionManifest {
    pub fn parse_json(raw: &str) -> Result<Self, MinecraftMetaError> {
        let manifest: Self = serde_json::from_str(raw)
            .map_err(|e| MinecraftMetaError::MalformedJson(e.to_string()))?;
        for v in &manifest.versions {
            validate_official_url(&v.url)?;
        }
        Ok(manifest)
    }

    pub fn find(&self, id: &str) -> Option<&VersionSummary> {
        self.versions.iter().find(|v| v.id == id)
    }

    pub fn filtered(&self, include_snapshots: bool) -> Vec<&VersionSummary> {
        self.versions
            .iter()
            .filter(|v| {
                v.kind == VersionKind::Release
                    || (include_snapshots && v.kind == VersionKind::Snapshot)
            })
            .collect()
    }

    pub fn filtered_by_category(&self, filter: VersionCategoryFilter) -> Vec<&VersionSummary> {
        self.versions
            .iter()
            .filter(|v| match filter {
                VersionCategoryFilter::All => true,
                VersionCategoryFilter::Releases => v.kind == VersionKind::Release,
                VersionCategoryFilter::Snapshots => v.kind == VersionKind::Snapshot,
                VersionCategoryFilter::OldBeta => v.kind == VersionKind::OldBeta,
                VersionCategoryFilter::OldAlpha => v.kind == VersionKind::OldAlpha,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInfo {
    #[serde(default)]
    pub path: Option<String>,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndexInfo {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default)]
    pub total_size: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersionRequirement {
    #[serde(default)]
    pub component: String,
    pub major_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OsRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<ArtifactInfo>,
    #[serde(default)]
    pub classifiers: Option<BTreeMap<String, ArtifactInfo>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryExtract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
    #[serde(default)]
    pub rules: Option<Vec<Rule>>,
    #[serde(default)]
    pub natives: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub extract: Option<LibraryExtract>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgValue {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgumentEntry {
    Literal(String),
    Conditional { rules: Vec<Rule>, value: ArgValue },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ArgumentsSection {
    #[serde(default)]
    pub game: Vec<ArgumentEntry>,
    #[serde(default)]
    pub jvm: Vec<ArgumentEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionDownloads {
    pub client: ArtifactInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionMetadata {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: Option<VersionKind>,
    pub main_class: String,
    pub assets: String,
    pub asset_index: AssetIndexInfo,
    pub downloads: VersionDownloads,
    #[serde(default)]
    pub java_version: Option<JavaVersionRequirement>,
    #[serde(default)]
    pub libraries: Vec<LibraryEntry>,
    #[serde(default)]
    pub arguments: Option<ArgumentsSection>,
    #[serde(default)]
    pub minecraft_arguments: Option<String>,
}

impl VersionMetadata {
    pub fn parse_json(raw: &str) -> Result<Self, MinecraftMetaError> {
        let meta: Self = serde_json::from_str(raw)
            .map_err(|e| MinecraftMetaError::MalformedJson(e.to_string()))?;
        if meta.id.trim().is_empty() || meta.main_class.trim().is_empty() {
            return Err(MinecraftMetaError::MissingField("id or mainClass".into()));
        }
        validate_safe_relative_path(&meta.id)?;
        validate_official_url(&meta.downloads.client.url)?;
        validate_official_url(&meta.asset_index.url)?;
        for lib in &meta.libraries {
            if let Some(ref dl) = lib.downloads {
                if let Some(ref art) = dl.artifact {
                    validate_official_url(&art.url)?;
                    if let Some(ref p) = art.path {
                        validate_safe_relative_path(p)?;
                    }
                }
                if let Some(ref cls) = dl.classifiers {
                    for art in cls.values() {
                        validate_official_url(&art.url)?;
                        if let Some(ref p) = art.path {
                            validate_safe_relative_path(p)?;
                        }
                    }
                }
            }
        }
        Ok(meta)
    }

    pub fn required_java_major(&self) -> u32 {
        self.java_version
            .as_ref()
            .map(|j| j.major_version)
            .unwrap_or(8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetIndex {
    pub objects: BTreeMap<String, AssetObject>,
}

impl AssetIndex {
    pub fn parse_json(raw: &str) -> Result<Self, MinecraftMetaError> {
        let idx: Self = serde_json::from_str(raw)
            .map_err(|e| MinecraftMetaError::MalformedJson(e.to_string()))?;
        for obj in idx.objects.values() {
            if obj.hash.len() < 4 || !obj.hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(MinecraftMetaError::MalformedJson(format!(
                    "invalid asset sha1 hash '{}'",
                    obj.hash
                )));
            }
        }
        Ok(idx)
    }
}

pub fn current_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

pub fn current_os_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86"
    }
}

/// Evaluates Mojang `rules` array for the target OS, arch, and active feature flags.
pub fn evaluate_rules(
    rules: Option<&[Rule]>,
    os_name: &str,
    os_arch: &str,
    enabled_features: &HashSet<&str>,
) -> bool {
    let Some(rules) = rules else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        let mut matches = true;
        if let Some(ref os) = rule.os {
            if let Some(ref name) = os.name {
                if name != os_name {
                    matches = false;
                }
            }
            if let Some(ref arch) = os.arch {
                if arch != os_arch {
                    matches = false;
                }
            }
        }
        if let Some(ref feats) = rule.features {
            for (k, expected) in feats {
                if enabled_features.contains(k.as_str()) != *expected {
                    matches = false;
                }
            }
        }
        if matches {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

/// Converts Maven coordinates `group:artifact:version[:classifier]` to a relative path.
pub fn maven_coord_to_path(coord: &str) -> Result<PathBuf, MinecraftMetaError> {
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() < 3 || parts.len() > 4 {
        return Err(MinecraftMetaError::UnsafePath(coord.to_owned()));
    }
    let group_path = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let file = if parts.len() == 4 {
        format!("{artifact}-{version}-{}.jar", parts[3])
    } else {
        format!("{artifact}-{version}.jar")
    };
    validate_safe_relative_path(&format!("{group_path}/{artifact}/{version}/{file}"))
}
