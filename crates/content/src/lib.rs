use outpost_shared::{ModLoader, OutpostError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Mod,
    Modpack,
    ResourcePack,
    Shader,
    Map,
    World,
    Datapack,
    Skin,
    Addon,
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentProviderKind {
    OutpostNative,
    Modrinth,
    CurseForge,
    CustomRepo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentItem {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: ContentKind,
    pub provider: ContentProviderKind,
    pub loader: ModLoader,
    pub dependencies: Vec<String>,
    pub game_version: String,
    pub downloads: u64,
}

/// Detects duplicate IDs and missing dependencies in a proposed installation set.
pub fn validate_dependency_set(items: &[ContentItem]) -> Result<()> {
    let mut seen = HashSet::new();
    for item in items {
        if !seen.insert(item.id.as_str()) {
            return Err(OutpostError::DependencyConflict(format!(
                "duplicate content item: {}",
                item.id
            )));
        }
    }
    for item in items {
        for dep in &item.dependencies {
            if !seen.contains(dep.as_str()) {
                return Err(OutpostError::DependencyConflict(format!(
                    "{} requires missing dependency: {dep}",
                    item.id
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_missing_dependency() {
        let items = vec![ContentItem {
            id: "cool-mod".into(),
            name: "Cool Mod".into(),
            version: "1.0.0".into(),
            kind: ContentKind::Mod,
            provider: ContentProviderKind::OutpostNative,
            loader: ModLoader::OutpostWasm,
            dependencies: vec!["core-lib".into()],
            game_version: "0.1.0".into(),
            downloads: 100,
        }];
        assert!(validate_dependency_set(&items).is_err());
    }
}
