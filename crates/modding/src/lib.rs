use outpost_shared::{ModLoader, PLUGIN_API_VERSION};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxCapability {
    ReadWorld,
    RegisterBlocks,
    RegisterItems,
    RegisterRecipes,
    UiExtension,
    AudioExtension,
    NetworkClient,
    FilesystemScoped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub loader: ModLoader,
    pub sha256: String,
    pub capabilities: Vec<SandboxCapability>,
    pub dependencies: Vec<String>,
    pub signed: bool,
}

impl ModManifest {
    pub fn is_api_compatible(&self) -> bool {
        self.api_version == PLUGIN_API_VERSION
    }

    pub fn requires_native_warning(&self) -> bool {
        self.loader == ModLoader::OutpostNative
    }
}
