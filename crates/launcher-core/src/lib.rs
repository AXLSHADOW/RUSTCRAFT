pub mod accounts;
pub mod config;
pub mod diagnostics;
pub mod discovery;
pub mod ipc;
pub mod java_runtime;
pub mod launch_cmd;
pub mod minecraft;
pub mod mojang_download;
pub mod offline_profiles;
pub mod process;

pub const OUTPOST_PRODUCT_NAME: &str = "OUTPOST Launcher";
pub const OUTPOST_DISCLAIMER: &str =
    "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT. OUTPOST Launcher is an independent third-party launcher and is not affiliated with Mojang Studios or Microsoft Corporation.";

use outpost_authentication::{MicrosoftAuthConfig, SavedAccount};
use outpost_core::HardwareProfile;
use outpost_downloads::DownloadQueue;
use outpost_instances::{DuplicationOptions, InstanceConfig};
use outpost_shared::{ModLoader, OutpostError, Result, OUTPOST_VERSION};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherLayout {
    ModernSidebar,
    CompactClassic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    En,
    Hi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherSettings {
    pub layout: LauncherLayout,
    pub theme: ThemeMode,
    pub accent_color: String,
    pub gradient_enabled: bool,
    pub language: Language,
    pub performance_mode: bool,
    pub discord_rich_presence: bool,
    pub crash_log_sharing_opt_in: bool,
    pub default_tab: String,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            layout: LauncherLayout::ModernSidebar,
            theme: ThemeMode::Dark,
            accent_color: "#22c55e".into(),
            gradient_enabled: true,
            language: Language::En,
            performance_mode: false,
            discord_rich_presence: false,
            crash_log_sharing_opt_in: false,
            default_tab: "dashboard".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashDiagnosis {
    pub category: String,
    pub confidence: String,
    pub summary: String,
    pub suggested_action: String,
}

/// Conservative pattern-based crash analyzer. Never claims certainty without evidence.
pub fn analyze_crash_log(log_text: &str) -> CrashDiagnosis {
    let lower = log_text.to_ascii_lowercase();
    if lower.contains("unsupportedclassversionerror")
        || lower.contains("compiled by a more recent version of the java runtime")
    {
        CrashDiagnosis {
            category: "Incompatible Java Version".into(),
            confidence: "High".into(),
            summary: "Java failed to start Minecraft because the selected Java runtime is too old for this Minecraft version.".into(),
            suggested_action: "Download or select the Java version required by this Minecraft release.".into(),
        }
    } else if lower.contains("no java runtime") || lower.contains("java executable does not exist")
    {
        CrashDiagnosis {
            category: "Missing Java Runtime".into(),
            confidence: "High".into(),
            summary: "No compatible Java runtime executable was found on this system.".into(),
            suggested_action: "Use 'Download Required Java' in Settings or Installations.".into(),
        }
    } else if lower.contains("outofmemoryerror")
        || lower.contains("out of memory")
        || lower.contains("java heap space")
        || lower.contains("oom")
    {
        CrashDiagnosis {
            category: "Out of Memory".into(),
            confidence: "Likely".into(),
            summary: "The process appears to have exhausted available JVM heap or system memory."
                .into(),
            suggested_action:
                "Increase Maximum RAM allocation in Settings or close background applications."
                    .into(),
        }
    } else if lower.contains("unsatisfiedlinkerror") || lower.contains("failed to load library") {
        CrashDiagnosis {
            category: "Native Library Loading Failure".into(),
            confidence: "Likely".into(),
            summary: "Minecraft could not load a required native library (LWJGL/OS native).".into(),
            suggested_action:
                "Click 'Repair / Verify' on the active installation to re-extract natives.".into(),
        }
    } else if lower.contains("classnotfoundexception") || lower.contains("noclassdeffounderror") {
        CrashDiagnosis {
            category: "Missing Minecraft Library".into(),
            confidence: "Likely".into(),
            summary: "A required Minecraft or library class was missing from the classpath.".into(),
            suggested_action:
                "Run 'Verify Files' or 'Repair Installation' to re-download missing libraries."
                    .into(),
        }
    } else if lower.contains("sha-1 hash mismatch")
        || lower.contains("corrupt jarfile")
        || lower.contains("zipexception")
    {
        CrashDiagnosis {
            category: "Corrupted Game File".into(),
            confidence: "High".into(),
            summary: "A downloaded game file failed integrity verification or archive validation."
                .into(),
            suggested_action:
                "Click 'Repair Installation' to re-download and verify affected files.".into(),
        }
    } else if lower.contains("does not have a valid minecraft: java edition entitlement")
        || lower.contains("missingentitlement")
    {
        CrashDiagnosis {
            category: "Missing Minecraft Entitlement".into(),
            confidence: "High".into(),
            summary: "Your Microsoft account signed in, but does not own Minecraft: Java Edition."
                .into(),
            suggested_action: "Sign in with a Microsoft account that owns Minecraft: Java Edition."
                .into(),
        }
    } else if lower.contains("glfw error")
        || lower.contains("pixel format not accelerated")
        || lower.contains("opengl")
    {
        CrashDiagnosis {
            category: "Graphics Initialization Failure".into(),
            confidence: "Likely".into(),
            summary: "Minecraft crashed while initializing OpenGL / GLFW graphics.".into(),
            suggested_action:
                "Update your GPU drivers and verify your display/resolution settings.".into(),
        }
    } else if lower.contains("shader") || lower.contains("wgsl") {
        CrashDiagnosis {
            category: "Shader Compilation Failure".into(),
            confidence: "Likely".into(),
            summary: "A graphics shader failed to compile on the current GPU driver.".into(),
            suggested_action: "Update GPU drivers or disable custom shader packs.".into(),
        }
    } else if lower.contains("device lost") || lower.contains("vulkan") || lower.contains("wgpu") {
        CrashDiagnosis {
            category: "GPU Driver Error".into(),
            confidence: "Possible".into(),
            summary: "The graphics backend reported a device or driver error.".into(),
            suggested_action:
                "Verify GPU drivers and try switching graphics backend or resolution.".into(),
        }
    } else if lower.contains("no space left on device") || lower.contains("disk full") {
        CrashDiagnosis {
            category: "Insufficient Disk Space".into(),
            confidence: "High".into(),
            summary: "The target drive ran out of free disk space.".into(),
            suggested_action:
                "Free up disk space or choose a different game directory in Settings.".into(),
        }
    } else if lower.contains("access is denied") || lower.contains("permission denied") {
        CrashDiagnosis {
            category: "File Permission Error".into(),
            confidence: "Likely".into(),
            summary: "OUTPOST or Minecraft was denied permission to read or write a required file."
                .into(),
            suggested_action: "Check folder permissions or choose a user-writable game directory."
                .into(),
        }
    } else if lower.contains("dns")
        || lower.contains("tls")
        || lower.contains("certificate")
        || lower.contains("timed out")
        || lower.contains("connection refused")
    {
        CrashDiagnosis {
            category: "Network Connectivity Failure".into(),
            confidence: "Likely".into(),
            summary: "The launcher could not reach Mojang, Adoptium, or Microsoft services.".into(),
            suggested_action:
                "Check your internet connection, firewall, or proxy settings and retry.".into(),
        }
    } else {
        CrashDiagnosis {
            category: "Unclassified Runtime Failure".into(),
            confidence: "Uncertain".into(),
            summary: "Insufficient evidence in the captured logs to pinpoint the exact crash cause automatically.".into(),
            suggested_action: "Inspect or export the full diagnostic report for detailed analysis.".into(),
        }
    }
}

pub struct LauncherCore {
    pub version: &'static str,
    pub settings: LauncherSettings,
    pub hardware: HardwareProfile,
    pub accounts: Vec<SavedAccount>,
    pub selected_account: Option<Uuid>,
    pub instances: Vec<InstanceConfig>,
    pub downloads: DownloadQueue,
    pub microsoft_auth: MicrosoftAuthConfig,
}

impl LauncherCore {
    pub fn new() -> Self {
        let mut default_instance =
            InstanceConfig::new("Outpost Vanilla", OUTPOST_VERSION, ModLoader::None);
        default_instance.description = "Default isolated Outpost installation.".into();
        default_instance.pinned = true;

        Self {
            version: OUTPOST_VERSION,
            settings: LauncherSettings::default(),
            hardware: HardwareProfile::detect(),
            accounts: Vec::new(),
            selected_account: None,
            instances: vec![default_instance],
            downloads: DownloadQueue::default(),
            microsoft_auth: MicrosoftAuthConfig::from_env(),
        }
    }

    pub fn add_offline_account(&mut self, username: &str) -> Result<SavedAccount> {
        let mut account = SavedAccount::new_offline(username)?;
        if self.accounts.iter().any(|a| a.uuid == account.uuid) {
            return Err(OutpostError::Auth(
                "An offline account with that username already exists.".into(),
            ));
        }
        if self.accounts.is_empty() {
            account.is_default = true;
            self.selected_account = Some(account.uuid);
        }
        self.accounts.push(account.clone());
        Ok(account)
    }

    pub fn create_instance(
        &mut self,
        name: &str,
        version: &str,
        loader: ModLoader,
    ) -> InstanceConfig {
        let instance = InstanceConfig::new(name, version, loader);
        self.instances.push(instance.clone());
        instance
    }

    pub fn duplicate_instance(
        &mut self,
        id: Uuid,
        new_name: &str,
        _opts: &DuplicationOptions,
    ) -> Result<InstanceConfig> {
        let source = self
            .instances
            .iter()
            .find(|i| i.id == id)
            .ok_or_else(|| OutpostError::Instance("Source instance not found.".into()))?
            .clone();
        let mut copy = InstanceConfig::new(new_name, source.game_version, source.loader);
        copy.description = source.description;
        copy.graphics = source.graphics;
        copy.default_game_mode = source.default_game_mode;
        self.instances.push(copy.clone());
        Ok(copy)
    }
}

impl Default for LauncherCore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_offline_account_and_rejects_duplicate() {
        let mut core = LauncherCore::new();
        let acc = core.add_offline_account("Explorer").unwrap();
        assert_eq!(core.selected_account, Some(acc.uuid));
        assert!(core.add_offline_account("explorer").is_err());
    }

    #[test]
    fn crash_analyzer_reports_uncertainty_when_unknown() {
        let diag = analyze_crash_log("unexpected exit code 1");
        assert_eq!(diag.confidence, "Uncertain");
    }
}
