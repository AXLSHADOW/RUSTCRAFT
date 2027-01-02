//! Application state, backend orchestration, and OS helpers for OUTPOST Launcher.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::prelude::*;
use outpost_authentication::microsoft_device::AuthError;
use outpost_authentication::microsoft_oauth::validate_ms_client_id;
use outpost_authentication::provider::AuthProviderStatus;
use outpost_launcher_core::accounts::{
    microsoft_provider_status, refresh_or_load_session, resolve_ms_client_id_with_config,
    run_browser_auth_flow, BrowserAuthStage, OfflineLaunchEligibility, OutpostAccountRegistry,
    OutpostAccountSummary,
};
use outpost_launcher_core::config::{LaunchMode, OutpostInstallationConfig, OutpostLauncherConfig};
use outpost_launcher_core::diagnostics::DiagnosticsManager;
use outpost_launcher_core::java_runtime::{
    detect_java_runtimes_with_managed, download_managed_temurin_jre, estimate_required_java_major,
    select_compatible_runtime, JavaDownloadProgress, JavaRuntimeInfo,
};
use outpost_launcher_core::minecraft::{
    VersionCategoryFilter, VersionKind, VersionManifest, VersionMetadata,
};
use outpost_launcher_core::mojang_download::{
    build_http_client, build_local_installed_paths, discover_installed_versions,
    fetch_version_manifest, inspect_local_installation, install_minecraft_version,
    load_cached_manifest, save_cached_manifest, InstallProgress, InstalledVersionPaths,
    LocalInstalledVersion,
};
use outpost_launcher_core::offline_profiles::OfflineProfileRegistry;
use outpost_launcher_core::process::GameProcessManager;
use outpost_launcher_core::{CrashDiagnosis, OUTPOST_PRODUCT_NAME};
use outpost_shared::OUTPOST_VERSION;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::theme::ThemePreset;

pub const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/outpost/outpost_logo.png");
pub const SPLASH_PNG_BYTES: &[u8] = include_bytes!("../../../assets/outpost/outpost_splash.png");
pub const ICON_256_PNG_BYTES: &[u8] =
    include_bytes!("../../../assets/outpost/outpost_icon_256.png");
pub const BG_CASTLE_PNG_BYTES: &[u8] = include_bytes!("../../../assets/outpost/bg_castle.png");
pub const BG_SUNSET_PNG_BYTES: &[u8] = include_bytes!("../../../assets/outpost/bg_sunset.png");
pub const BG_PORTAL_HERO_BYTES: &[u8] =
    include_bytes!("../../../assets/outpost/bg_portal_hero.png");
pub const BG_EXPEDITION_ATLAS_BYTES: &[u8] =
    include_bytes!("../../../assets/outpost/bg_expedition_atlas.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LauncherTab {
    #[default]
    Play,
    Accounts,
    Installations,
    Settings,
    Logs,
    About,
    Changelog,
}

/// Authoritative launch-readiness summary shared by the Play screen and launch pipeline
/// so displayed mode indicators never contradict launch eligibility or errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchReadiness {
    Ready,
    NeedsCachedAuthForOffline,
    OnlineAuthDisabled,
    NeedsOnlineSignIn,
    MissingMinecraftLicense,
}

impl LaunchReadiness {
    pub fn resolve(
        launch_mode: LaunchMode,
        ms_auth_enabled: bool,
        active_ms_owns_java: Option<bool>,
        offline_eligible: bool,
        has_dev_offline_profile: bool,
    ) -> Self {
        match launch_mode {
            LaunchMode::Offline => {
                if has_dev_offline_profile || offline_eligible {
                    Self::Ready
                } else {
                    Self::NeedsCachedAuthForOffline
                }
            }
            LaunchMode::Online => {
                if !ms_auth_enabled {
                    Self::OnlineAuthDisabled
                } else {
                    match active_ms_owns_java {
                        None => Self::NeedsOnlineSignIn,
                        Some(false) => Self::MissingMinecraftLicense,
                        Some(true) => Self::Ready,
                    }
                }
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }

    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Ready => "Ready to Play",
            Self::NeedsCachedAuthForOffline => "Offline Active",
            Self::NeedsOnlineSignIn => "Sign-In Needed",
            Self::OnlineAuthDisabled => "Coming Later",
            Self::MissingMinecraftLicense => "No License",
        }
    }

    pub fn mode_status_label(&self, launch_mode: LaunchMode) -> String {
        match (launch_mode, self) {
            (LaunchMode::Offline, Self::Ready) => "Mode: Offline — Ready".into(),
            (LaunchMode::Offline, Self::NeedsCachedAuthForOffline) => {
                "Mode: Offline — Active (Local Management)".into()
            }
            (LaunchMode::Online, Self::Ready) => "Mode: Online — Ready".into(),
            (LaunchMode::Online, Self::OnlineAuthDisabled) => "Mode: Online — Coming Later".into(),
            (LaunchMode::Online, Self::NeedsOnlineSignIn) => "Mode: Online — Signed Out".into(),
            (LaunchMode::Online, Self::MissingMinecraftLicense) => {
                "Mode: Online — No MC License".into()
            }
            (mode, _) => format!("Mode: {}", mode.label()),
        }
    }

    pub fn requires_accounts_screen(&self) -> bool {
        !self.is_ready()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeViewMode {
    #[default]
    Atlas,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JavaScanState {
    #[default]
    NotChecked,
    Scanning,
    Checked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaRuntimeStatus {
    NotChecked,
    Scanning,
    Downloading {
        major_version: u32,
        stage: String,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
    },
    Ready {
        runtime: JavaRuntimeInfo,
        required_major: u32,
    },
    Incompatible {
        installed: JavaRuntimeInfo,
        required_major: u32,
    },
    Missing {
        required_major: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LaunchPhase {
    #[default]
    ReadyToPlay,
    CheckingInstallation,
    Downloading {
        stage: String,
        completed: usize,
        total: usize,
        bytes: u64,
    },
    VerifyingFiles,
    PreparingLaunch,
    Launching,
    GameRunning {
        pid: Option<u32>,
    },
    LaunchFailed(String),
}

impl LaunchPhase {
    pub fn button_label(&self) -> &'static str {
        match self {
            Self::ReadyToPlay => "PLAY",
            Self::CheckingInstallation => "CHECKING...",
            Self::Downloading { .. } => "DOWNLOADING...",
            Self::VerifyingFiles => "VERIFYING...",
            Self::PreparingLaunch => "PREPARING...",
            Self::Launching => "LAUNCHING...",
            Self::GameRunning { .. } => "GAME RUNNING",
            Self::LaunchFailed(_) => "RETRY LAUNCH",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::CheckingInstallation
                | Self::Downloading { .. }
                | Self::VerifyingFiles
                | Self::PreparingLaunch
                | Self::Launching
        )
    }

    pub fn can_cancel(&self) -> bool {
        matches!(
            self,
            Self::CheckingInstallation | Self::Downloading { .. } | Self::VerifyingFiles
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastNotification {
    pub message: String,
    pub kind: ToastKind,
    pub created_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmDialogKind {
    DeleteInstallation { id: Uuid, name: String },
    RemoveAccount { key: String, username: String },
    DeleteOfflineProfile { id: Uuid, username: String },
    RemoveManagedJava { path: PathBuf, major: u32 },
    ResetSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusedInput {
    #[default]
    None,
    ModalInstallName,
    VersionSearch,
    SettingsJvmArgs,
    SettingsGameDir,
    AccountsClientId,
    OfflineUsername,
}

#[derive(Debug, Clone, Default)]
pub struct CreateInstallModal {
    pub open: bool,
    pub name: String,
    pub version_id: String,
}

#[derive(Component, Clone)]
pub struct TooltipText(pub String);

#[derive(Debug, Component, Clone, PartialEq, Eq)]
pub enum OutpostAction {
    // Window chrome
    WindowMinimize,
    WindowMaximizeToggle,
    WindowClose,
    ToggleSidebar,
    SwitchTab(LauncherTab),

    // Play & Launch
    PlayOrInstall,
    SetLaunchMode(LaunchMode),
    SetHomeViewMode(HomeViewMode),
    CancelInstall,
    StopGame,
    #[allow(dead_code)]
    DismissWelcome,

    // Accounts
    StartMicrosoftSignIn,
    CancelMicrosoftSignIn,
    SaveMsClientId,
    SwitchAccount(String),
    RequestRemoveAccount(String),

    // Offline Profiles (for offline-mode servers & single-player)
    CreateOfflineProfile,
    SelectOfflineProfile(Uuid),
    RenameOfflineProfile(Uuid),
    RequestDeleteOfflineProfile(Uuid),

    // Installations & Versions
    FetchManifest,
    SelectInstallation(Uuid),
    InstallSelectedVersion,
    VerifyOrRepairInstallation(Uuid),
    OpenCreateInstallModal,
    CloseCreateInstallModal,
    ConfirmCreateInstall,
    ModalCycleVersion,
    DuplicateInstallation(Uuid),
    RequestDeleteInstallation(Uuid),
    SelectManifestVersion(String),
    SetVersionCategory(VersionCategoryFilter),
    LoadMoreVersions,

    // Confirm modal
    ConfirmDialogAccept,
    ConfirmDialogCancel,

    // Settings & Java
    DetectJavaRuntimes,
    CycleJavaRuntime,
    ToggleAutoJava,
    DownloadRequiredJava(u32),
    CancelJavaDownload,
    RequestRemoveManagedJava(PathBuf, u32),
    RamDown,
    RamUp,
    SetRamPreset(u32),
    ToggleSnapshots,
    CycleWindowMode,
    SetResolutionPreset(u32, u32),
    ToggleDiagnostics,
    ToggleReducedMotion,
    ToggleCloseOnExit,
    SetThemePreset(String),
    ToggleSubtleTextures,
    ApplyJvmArgs,
    ApplyGameDir,
    ResetGameDir,
    RequestResetSettings,
    ClearDownloadCache,
    OpenMinecraftDir,
    OpenOutpostDir,

    // Logs & Diagnostics
    RefreshLogs,
    ScanInstallationHealth,
    AnalyzeLatestCrash,
    ClearDiagnosticHistory,
    CopyDiagnostics,
    OpenLogsDir,
    ExportDiagnosticReport,

    // Inputs
    FocusInput(FocusedInput),
}

pub enum BackgroundEvent {
    BackgroundImageDecoded {
        slot: u8,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    ManifestLoaded(Result<VersionManifest, String>),
    InstallProgress(InstallProgress),
    InstallFinished(Result<(VersionMetadata, InstalledVersionPaths), String>),
    JavaDownloadProgress(JavaDownloadProgress),
    JavaDownloadFinished(Result<JavaRuntimeInfo, String>),
    JavaScanFinished(Vec<JavaRuntimeInfo>),
    AuthStageChanged(BrowserAuthStage),
    AuthCompleted(Result<OutpostAccountSummary, String>),
    LaunchReady {
        meta: VersionMetadata,
        paths: InstalledVersionPaths,
        username: String,
        uuid: Uuid,
        access_token: String,
        user_type: String,
        client_id: String,
    },
    LaunchError(String),
}

#[derive(Resource)]
pub struct OutpostLauncherState {
    pub runtime: tokio::runtime::Runtime,
    pub config_dir: PathBuf,
    pub config_path: PathBuf,
    pub accounts_path: PathBuf,
    pub offline_profiles_path: PathBuf,
    pub mc_root_dir: PathBuf,
    pub runtimes_dir: PathBuf,
    pub config: OutpostLauncherConfig,
    pub accounts: OutpostAccountRegistry,
    pub offline_profiles: OfflineProfileRegistry,
    pub offline_username_input: String,
    pub offline_profile_error: Option<String>,
    pub manifest: Option<VersionManifest>,
    pub local_versions: Vec<LocalInstalledVersion>,
    pub java_runtimes: Vec<JavaRuntimeInfo>,
    pub selected_java_idx: usize,
    pub java_scan_state: JavaScanState,
    pub java_download_in_progress: bool,
    pub java_download_target_major: Option<u32>,
    pub java_download_progress: Option<JavaDownloadProgress>,
    pub java_download_cancel: Arc<AtomicBool>,
    pub diagnostics: Option<Arc<DiagnosticsManager>>,
    pub process: GameProcessManager,
    pub active_tab: LauncherTab,
    pub home_view_mode: HomeViewMode,
    pub sidebar_collapsed: bool,
    pub reduced_motion: bool,
    pub launch_phase: LaunchPhase,
    pub status_banner: String,
    pub install_progress: Option<InstallProgress>,
    pub auth_stage: Option<BrowserAuthStage>,
    pub auth_cancel_tx: Option<watch::Sender<bool>>,
    pub auth_in_progress: bool,
    pub auth_error: Option<String>,
    pub accounts_client_id_input: String,
    pub toasts: Vec<ToastNotification>,
    pub confirm_dialog: Option<ConfirmDialogKind>,
    pub create_modal: CreateInstallModal,
    pub focused_input: FocusedInput,
    pub version_search: String,
    pub version_category: VersionCategoryFilter,
    pub version_show_limit: usize,
    pub settings_jvm_args: String,
    pub settings_game_dir: String,
    pub last_diagnosis: Option<CrashDiagnosis>,
    pub crash_context_excerpt: Option<String>,
    pub install_scan_summary: Option<String>,
    pub log_refresh_nonce: u64,
    pub bg_tx: mpsc::UnboundedSender<BackgroundEvent>,
    pub bg_rx: Mutex<mpsc::UnboundedReceiver<BackgroundEvent>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub logo_handle: Option<Handle<Image>>,
    pub splash_handle: Option<Handle<Image>>,
    pub icon_handle: Option<Handle<Image>>,
    pub bg_castle_handle: Option<Handle<Image>>,
    pub bg_sunset_handle: Option<Handle<Image>>,
    pub bg_portal_hero_handle: Option<Handle<Image>>,
    pub bg_atlas_handle: Option<Handle<Image>>,
    pub hovered_tooltip: Option<String>,
    pub last_progress_ui_refresh: Option<Instant>,
    pub ui_dirty: bool,
}

impl OutpostLauncherState {
    pub fn init() -> Self {
        Self::init_with_java_scan(true)
    }

    pub fn init_fast() -> Self {
        Self::init_with_java_scan(false)
    }

    fn init_with_java_scan(sync_java_scan: bool) -> Self {
        let worker_threads = if std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            <= 2
        {
            1
        } else {
            2
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(worker_threads)
            .enable_all()
            .build()
            .expect("failed to create OUTPOST Tokio runtime");

        let data_dir = default_outpost_data_dir();
        let config_dir = data_dir.join("config");
        let config_path = config_dir.join("outpost_config.json");
        let legacy_path = config_dir.join("launcher_config.json");
        let (mut config, warning) =
            OutpostLauncherConfig::load_or_migrate(&config_path, Some(&legacy_path));

        let accounts_path = config_dir.join("accounts.json");
        let accounts = OutpostAccountRegistry::load_or_default(&accounts_path);

        let offline_profiles_path = config_dir.join("offline_profiles.json");
        let (offline_profiles, offline_warn) =
            OfflineProfileRegistry::load_or_default(&offline_profiles_path);

        let mc_root_dir = config
            .minecraft_root_dir
            .clone()
            .unwrap_or_else(default_minecraft_root_dir);
        let runtimes_dir = data_dir.join("runtimes");

        let diagnostics = if config.diagnostic_logging {
            DiagnosticsManager::new(data_dir.join("logs"))
                .ok()
                .map(Arc::new)
        } else {
            None
        };

        if let (Some(ref d), Some(ref w)) = (&diagnostics, &warning) {
            d.log_launcher("WARN", w);
        }
        if let (Some(ref d), Some(ref w)) = (&diagnostics, &offline_warn) {
            d.log_launcher("WARN", w);
        }
        if let Some(ref d) = diagnostics {
            d.log_launcher(
                "INFO",
                &format!("{OUTPOST_PRODUCT_NAME} v{OUTPOST_VERSION} initialized"),
            );
        }

        let (java_runtimes, java_scan_state, selected_java_idx) = if sync_java_scan {
            let runtimes = detect_java_runtimes_with_managed(Some(&runtimes_dir));
            let selected = config
                .active_installation()
                .java_exe
                .as_ref()
                .and_then(|saved| runtimes.iter().position(|r| &r.path == saved))
                .unwrap_or(0);
            (runtimes, JavaScanState::Checked, selected)
        } else {
            (Vec::new(), JavaScanState::NotChecked, 0)
        };

        let manifest = load_cached_manifest(&mc_root_dir);
        let local_versions = discover_installed_versions(&mc_root_dir);

        // Automatically import existing local Minecraft installations without overwriting user profiles.
        let mut imported_any = false;
        for lv in &local_versions {
            if lv.has_client_jar
                && !config
                    .installations
                    .iter()
                    .any(|inst| inst.version_id == lv.id)
            {
                let mut imported = OutpostInstallationConfig::default_installation(lv.id.clone());
                imported.name = format!("Detected {}", lv.id);
                config.installations.push(imported);
                imported_any = true;
            }
        }
        if imported_any {
            let _ = config.save(&config_path);
        }

        let process = GameProcessManager::new(true, Some(&config_dir));
        let status_banner = if let Some(stale) = process.stale_recovered_pid() {
            format!("Recovered from previous OUTPOST session (prior PID {stale})")
        } else if sync_java_scan && java_runtimes.is_empty() {
            "Java is required to play this Minecraft version.".into()
        } else if !config.microsoft_auth_enabled {
            format!(
                "Offline-first mode · {} local version(s) found",
                local_versions.len()
            )
        } else {
            "Ready to launch Minecraft".into()
        };

        let settings_jvm_args = config.active_installation().jvm_args.join(" ");
        let settings_game_dir = config
            .active_installation()
            .game_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let accounts_client_id_input = config
            .ms_client_id
            .as_deref()
            .and_then(|s| validate_ms_client_id(s).ok())
            .unwrap_or_default();

        let (bg_tx, bg_rx) = mpsc::unbounded_channel();

        Self {
            runtime,
            config_dir,
            config_path,
            accounts_path,
            offline_profiles_path,
            mc_root_dir,
            runtimes_dir,
            config,
            accounts,
            offline_profiles,
            offline_username_input: String::new(),
            offline_profile_error: None,
            manifest,
            local_versions,
            java_runtimes,
            selected_java_idx,
            java_scan_state,
            java_download_in_progress: false,
            java_download_target_major: None,
            java_download_progress: None,
            java_download_cancel: Arc::new(AtomicBool::new(false)),
            diagnostics,
            process,
            active_tab: LauncherTab::Play,
            home_view_mode: HomeViewMode::Atlas,
            sidebar_collapsed: false,
            reduced_motion: false,
            launch_phase: LaunchPhase::ReadyToPlay,
            status_banner,
            install_progress: None,
            auth_stage: None,
            auth_cancel_tx: None,
            auth_in_progress: false,
            auth_error: None,
            accounts_client_id_input,
            toasts: Vec::new(),
            confirm_dialog: None,
            create_modal: CreateInstallModal::default(),
            focused_input: FocusedInput::None,
            version_search: String::new(),
            version_category: VersionCategoryFilter::Releases,
            version_show_limit: 60,
            settings_jvm_args,
            settings_game_dir,
            last_diagnosis: None,
            crash_context_excerpt: None,
            install_scan_summary: None,
            log_refresh_nonce: 0,
            bg_tx,
            bg_rx: Mutex::new(bg_rx),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            logo_handle: None,
            splash_handle: None,
            icon_handle: None,
            bg_castle_handle: None,
            bg_sunset_handle: None,
            bg_portal_hero_handle: None,
            bg_atlas_handle: None,
            hovered_tooltip: None,
            last_progress_ui_refresh: None,
            ui_dirty: true,
        }
    }

    pub fn push_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.toasts.push(ToastNotification {
            message: message.into(),
            kind,
            created_at: Instant::now(),
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        self.ui_dirty = true;
    }

    pub fn theme_preset(&self) -> ThemePreset {
        ThemePreset::from_id(self.config.theme_preset.as_deref())
    }

    pub fn resolved_ms_client_id(&self) -> Result<String, AuthError> {
        resolve_ms_client_id_with_config(self.config.ms_client_id.as_deref())
    }

    pub fn microsoft_auth_status(&self) -> AuthProviderStatus {
        microsoft_provider_status(
            self.config.microsoft_auth_enabled,
            self.config.ms_client_id.as_deref(),
        )
    }

    /// Single centralized switch controlling whether Online mode is active in this build.
    /// Returns `true` only when Microsoft authentication is enabled and configured.
    pub fn online_mode_available(&self) -> bool {
        self.microsoft_auth_status().is_enabled()
    }

    pub fn offline_eligibility(&self) -> OfflineLaunchEligibility {
        self.accounts.offline_eligibility()
    }

    /// Single source of truth for whether the active launch mode can actually launch.
    pub fn launch_readiness(&self) -> LaunchReadiness {
        let has_dev_offline = {
            #[cfg(feature = "dev-offline-profiles")]
            {
                self.offline_profiles.active().is_some()
            }
            #[cfg(not(feature = "dev-offline-profiles"))]
            {
                false
            }
        };
        LaunchReadiness::resolve(
            self.config.launch_mode,
            self.microsoft_auth_status().is_enabled(),
            self.accounts.active().map(|a| a.owns_java_edition),
            self.offline_eligibility().is_eligible(),
            has_dev_offline,
        )
    }

    pub fn refresh_local_versions(&mut self) {
        self.local_versions = discover_installed_versions(&self.mc_root_dir);
        let mut imported_any = false;
        for lv in &self.local_versions {
            if lv.has_client_jar
                && !self
                    .config
                    .installations
                    .iter()
                    .any(|inst| inst.version_id == lv.id)
            {
                let mut imported = OutpostInstallationConfig::default_installation(lv.id.clone());
                imported.name = format!("Detected {}", lv.id);
                self.config.installations.push(imported);
                imported_any = true;
            }
        }
        if imported_any {
            let _ = self.config.save(&self.config_path);
        }
    }

    pub fn required_java_for_version(&self, version_id: &str) -> u32 {
        let json_path = self
            .mc_root_dir
            .join("versions")
            .join(version_id)
            .join(format!("{version_id}.json"));
        if let Ok(raw) = std::fs::read_to_string(&json_path) {
            if let Ok(meta) = VersionMetadata::parse_json(&raw) {
                return meta.required_java_major();
            }
        }
        estimate_required_java_major(version_id)
    }

    pub fn has_compatible_java_for(&self, version_id: &str) -> bool {
        let req = self.required_java_for_version(version_id);
        select_compatible_runtime(&self.java_runtimes, req).is_some()
    }

    /// Single source of truth for Java runtime UI status across Play, Installations, Settings, and Diagnostics.
    pub fn java_status_for_version(&self, version_id: &str) -> JavaRuntimeStatus {
        let required_major = self.required_java_for_version(version_id);
        if self.java_download_in_progress {
            let (stage, bytes_downloaded, total_bytes) = self
                .java_download_progress
                .as_ref()
                .map(|p| (p.stage.clone(), p.bytes_downloaded, p.total_bytes))
                .unwrap_or_else(|| (format!("Downloading Java {required_major}..."), 0, None));
            return JavaRuntimeStatus::Downloading {
                major_version: self.java_download_target_major.unwrap_or(required_major),
                stage,
                bytes_downloaded,
                total_bytes,
            };
        }
        match self.java_scan_state {
            JavaScanState::NotChecked => JavaRuntimeStatus::NotChecked,
            JavaScanState::Scanning => JavaRuntimeStatus::Scanning,
            JavaScanState::Checked => {
                if let Some(compat) = select_compatible_runtime(&self.java_runtimes, required_major)
                {
                    JavaRuntimeStatus::Ready {
                        runtime: compat.clone(),
                        required_major,
                    }
                } else if let Some(installed) = self
                    .java_runtimes
                    .get(self.selected_java_idx)
                    .or_else(|| self.java_runtimes.first())
                {
                    JavaRuntimeStatus::Incompatible {
                        installed: installed.clone(),
                        required_major,
                    }
                } else {
                    JavaRuntimeStatus::Missing { required_major }
                }
            }
        }
    }

    /// Starts an asynchronous Java runtime scan, preventing duplicate concurrent scans.
    pub fn start_java_scan(&mut self) {
        if self.java_scan_state == JavaScanState::Scanning {
            return;
        }
        let tx = self.bg_tx.clone();
        let managed_dir = self.runtimes_dir.clone();
        self.java_scan_state = JavaScanState::Scanning;
        self.status_banner = "Scanning for Java runtimes...".into();
        self.ui_dirty = true;

        self.runtime.spawn(async move {
            let found = tokio::task::spawn_blocking(move || {
                detect_java_runtimes_with_managed(Some(&managed_dir))
            })
            .await
            .unwrap_or_default();
            let _ = tx.send(BackgroundEvent::JavaScanFinished(found));
        });
    }

    pub fn start_java_download(&mut self, major_version: u32) {
        if self.java_download_in_progress {
            return;
        }
        let tx = self.bg_tx.clone();
        let managed_dir = self.runtimes_dir.clone();
        let cancel = Arc::clone(&self.java_download_cancel);
        cancel.store(false, Ordering::Relaxed);
        self.java_download_in_progress = true;
        self.java_download_target_major = Some(major_version);
        self.java_download_progress = Some(JavaDownloadProgress {
            stage: format!("Starting Eclipse Temurin Java {major_version} download..."),
            bytes_downloaded: 0,
            total_bytes: None,
        });
        self.status_banner = format!("Downloading Java {major_version} runtime...");
        self.ui_dirty = true;

        self.runtime.spawn(async move {
            let tx_prog = tx.clone();
            let res = download_managed_temurin_jre(major_version, &managed_dir, &cancel, |prog| {
                let _ = tx_prog.send(BackgroundEvent::JavaDownloadProgress(prog));
            })
            .await;
            let _ = tx.send(BackgroundEvent::JavaDownloadFinished(
                res.map_err(|e| e.to_string()),
            ));
        });
    }

    pub fn save_config(&mut self) {
        let _ = self.config.save(&self.config_path);
        self.ui_dirty = true;
    }

    pub fn save_accounts(&mut self) {
        let _ = self.accounts.save(&self.accounts_path);
        self.ui_dirty = true;
    }

    pub fn save_offline_profiles(&mut self) {
        let _ = self.offline_profiles.save(&self.offline_profiles_path);
        self.ui_dirty = true;
    }

    pub fn sync_installation_inputs(&mut self) {
        let inst = self.config.active_installation();
        self.settings_jvm_args = inst.jvm_args.join(" ");
        self.settings_game_dir = inst
            .game_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        if let Some(ref saved) = inst.java_exe {
            if let Some(idx) = self.java_runtimes.iter().position(|r| &r.path == saved) {
                self.selected_java_idx = idx;
            }
        }
    }

    pub fn active_game_dir(&self) -> PathBuf {
        self.config
            .active_installation()
            .game_dir
            .clone()
            .unwrap_or_else(|| self.mc_root_dir.clone())
    }

    pub fn is_version_installed_locally(&self, version_id: &str) -> bool {
        let ver_dir = self.mc_root_dir.join("versions").join(version_id);
        ver_dir.join(format!("{version_id}.json")).is_file()
            && ver_dir.join(format!("{version_id}.jar")).is_file()
    }

    pub fn version_kind_label(&self, version_id: &str) -> &'static str {
        if let Some(ref m) = self.manifest {
            if let Some(v) = m.find(version_id) {
                return match v.kind {
                    VersionKind::Release => "Release",
                    VersionKind::Snapshot => "Snapshot",
                    VersionKind::OldBeta => "Old Beta",
                    VersionKind::OldAlpha => "Old Alpha",
                    VersionKind::Unknown => "Unknown",
                };
            }
        }
        "Release"
    }

    pub fn latest_release_id(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.latest.release.as_str())
            .unwrap_or("Unavailable (refreshing)")
    }

    pub fn latest_snapshot_id(&self) -> &str {
        self.manifest
            .as_ref()
            .map(|m| m.latest.snapshot.as_str())
            .unwrap_or("Unavailable")
    }

    pub fn fetch_manifest_async(&self) {
        let tx = self.bg_tx.clone();
        let mc_root = self.mc_root_dir.clone();
        self.runtime.spawn(async move {
            let res = async {
                let client = build_http_client().map_err(|e| e.to_string())?;
                let manifest = fetch_version_manifest(&client)
                    .await
                    .map_err(|e| e.to_string())?;
                let _ = save_cached_manifest(&mc_root, &manifest);
                Ok(manifest)
            }
            .await;
            let _ = tx.send(BackgroundEvent::ManifestLoaded(res));
        });
    }

    pub fn start_install_or_launch(&mut self, launch_after: bool) {
        if self.launch_phase.is_busy() {
            return;
        }
        let version_id = self.config.active_installation().version_id.clone();

        if launch_after {
            let ms_status = self.microsoft_auth_status();
            let launch_mode = self.config.launch_mode;

            if launch_mode == LaunchMode::Online && !ms_status.is_enabled() {
                let msg = "Online mode requires Microsoft authentication to be enabled and configured. Switch to Offline mode to inspect local eligibility, or enable Microsoft authentication in outpost_config.json.".to_owned();
                self.status_banner = "Online mode unavailable (Microsoft auth disabled)".into();
                self.launch_phase = LaunchPhase::LaunchFailed(msg);
                self.push_toast(
                    "Online mode requires Microsoft authentication.",
                    ToastKind::Warning,
                );
                self.ui_dirty = true;
                return;
            }

            // In Offline mode, resolve the appropriate LaunchIdentity adapter and feed it
            // into the single shared local launch pipeline so credentials cannot leak across modes:
            // - With `dev-offline-profiles`: allows a selected development Offline Profile.
            // - Standard/release builds: strictly require a verified cached Microsoft account.
            if launch_mode == LaunchMode::Offline {
                let resolved_identity: Option<(
                    outpost_launcher_core::launch_cmd::LaunchIdentity,
                    &'static str,
                )> = {
                    #[cfg(feature = "dev-offline-profiles")]
                    {
                        if let Some(offline) = self.offline_profiles.active().cloned() {
                            Some((
                                outpost_launcher_core::launch_cmd::LaunchIdentity::DevOfflineProfile {
                                    username: offline.username,
                                    uuid: offline.uuid,
                                },
                                "Preparing offline launch",
                            ))
                        } else if self.offline_eligibility().is_eligible() {
                            self.accounts.active().cloned().map(|acc| {
                                (
                                    outpost_launcher_core::launch_cmd::LaunchIdentity::VerifiedCachedOffline {
                                        username: acc.username,
                                        uuid: acc.uuid,
                                    },
                                    "Preparing verified offline launch",
                                )
                            })
                        } else {
                            None
                        }
                    }
                    #[cfg(not(feature = "dev-offline-profiles"))]
                    {
                        if self.offline_eligibility().is_eligible() {
                            self.accounts.active().cloned().map(|acc| {
                                (
                                    outpost_launcher_core::launch_cmd::LaunchIdentity::VerifiedCachedOffline {
                                        username: acc.username,
                                        uuid: acc.uuid,
                                    },
                                    "Preparing verified offline launch",
                                )
                            })
                        } else {
                            None
                        }
                    }
                };

                // 1. Validate local installation completeness independently of account identity.
                let report = inspect_local_installation(&self.mc_root_dir, &version_id);
                if !report.is_complete_offline() {
                    let msg = format!(
                        "Installation incomplete: {}. Download or verify missing files in Installations.",
                        report.summary()
                    );
                    self.status_banner = report.summary();
                    self.launch_phase = LaunchPhase::LaunchFailed(msg);
                    self.push_toast(report.summary(), ToastKind::Warning);
                    self.ui_dirty = true;
                    return;
                }

                // 2. Validate Java runtime compatibility independently of account identity.
                let req_java = self.required_java_for_version(&version_id);
                if !self.has_compatible_java_for(&version_id) {
                    let msg = format!(
                        "Java {req_java}+ is required for Minecraft {version_id}. Install or select a compatible runtime in Settings."
                    );
                    self.status_banner = format!("Java {req_java}+ required");
                    self.launch_phase = LaunchPhase::LaunchFailed(msg);
                    self.push_toast(format!("Java {req_java}+ required."), ToastKind::Warning);
                    self.ui_dirty = true;
                    return;
                }

                // 3. Validate game-launch identity eligibility (never start Microsoft auth while Online is disabled).
                let Some((identity, stage_label)) = resolved_identity else {
                    let eligibility = self.offline_eligibility();
                    let msg = offline_launch_unavailable_message(
                        self.online_mode_available(),
                        outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled(),
                        eligibility.summary(),
                        eligibility.guidance(),
                    );
                    let banner = if !self.online_mode_available()
                        && !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled()
                    {
                        "Game launch requires verified identity (Online mode coming later)"
                            .to_owned()
                    } else {
                        eligibility.summary().to_string()
                    };
                    self.status_banner = banner.clone();
                    self.launch_phase = LaunchPhase::LaunchFailed(msg);
                    self.push_toast(banner, ToastKind::Info);
                    self.ui_dirty = true;
                    return;
                };

                let id_args = match identity.into_args() {
                    Ok(a) => a,
                    Err(e) => {
                        let msg = e.to_string();
                        self.status_banner = msg.clone();
                        self.launch_phase = LaunchPhase::LaunchFailed(msg);
                        self.ui_dirty = true;
                        return;
                    }
                };

                match build_local_installed_paths(&self.mc_root_dir, &version_id) {
                    Ok((meta, paths)) => {
                        let _ = self.bg_tx.send(BackgroundEvent::LaunchReady {
                            meta,
                            paths,
                            username: id_args.username,
                            uuid: id_args.uuid,
                            access_token: id_args.access_token,
                            user_type: id_args.user_type,
                            client_id: id_args.client_id,
                        });
                        self.launch_phase = LaunchPhase::PreparingLaunch;
                        self.status_banner = format!("{stage_label} for {version_id}...");
                        self.ui_dirty = true;
                        return;
                    }
                    Err(e) => {
                        let msg = format!("Failed to load local installation metadata: {e}");
                        self.status_banner = msg.clone();
                        self.launch_phase = LaunchPhase::LaunchFailed(msg);
                        self.ui_dirty = true;
                        return;
                    }
                }
            }

            // When Microsoft auth is disabled while Online mode is requested:
            if !ms_status.is_enabled() {
                let msg =
                    "Online mode requires Microsoft authentication to be enabled and configured."
                        .to_owned();
                self.status_banner = "Online mode unavailable (Microsoft auth disabled)".into();
                self.launch_phase = LaunchPhase::LaunchFailed(msg);
                self.ui_dirty = true;
                return;
            }

            let Some(acc) = self.accounts.active().cloned() else {
                self.status_banner =
                    "Microsoft sign-in required: add an account in Accounts before launching Minecraft."
                        .into();
                self.push_toast(
                    "Sign in with Microsoft before launching.",
                    ToastKind::Warning,
                );
                self.active_tab = LauncherTab::Accounts;
                self.ui_dirty = true;
                return;
            };
            if !acc.owns_java_edition {
                self.status_banner =
                    "Active Microsoft account does not own Minecraft: Java Edition.".into();
                self.push_toast(
                    "Active account lacks Minecraft: Java Edition entitlement.",
                    ToastKind::Error,
                );
                return;
            }
        }

        let mc_root = self.mc_root_dir.clone();
        let tx = self.bg_tx.clone();
        let cancel = Arc::clone(&self.cancel_flag);
        cancel.store(false, Ordering::Relaxed);
        let manifest_opt = self.manifest.clone();
        let active_account = self.accounts.active().cloned();
        let config_client_id = self.config.ms_client_id.clone();

        self.launch_phase = LaunchPhase::CheckingInstallation;
        self.install_progress = None;
        self.status_banner = format!("Checking Minecraft {version_id}...");
        self.ui_dirty = true;

        self.runtime.spawn(async move {
            let client = match build_http_client() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(BackgroundEvent::LaunchError(e.to_string()));
                    return;
                }
            };
            let manifest = match manifest_opt {
                Some(m) => m,
                None => match fetch_version_manifest(&client).await {
                    Ok(m) => {
                        let _ = tx.send(BackgroundEvent::ManifestLoaded(Ok(m.clone())));
                        m
                    }
                    Err(e) => {
                        let _ = tx.send(BackgroundEvent::LaunchError(format!(
                            "Failed to fetch official Mojang version manifest: {e}"
                        )));
                        return;
                    }
                },
            };

            let tx_prog = tx.clone();
            let res = install_minecraft_version(
                &client,
                &manifest,
                &version_id,
                &mc_root,
                cancel,
                move |prog| {
                    let _ = tx_prog.send(BackgroundEvent::InstallProgress(prog));
                },
            )
            .await;

            match res {
                Ok((meta, paths)) => {
                    if !launch_after {
                        let _ = tx.send(BackgroundEvent::InstallFinished(Ok((meta, paths))));
                        return;
                    }
                    let Some(acc) = active_account else {
                        let _ = tx.send(BackgroundEvent::LaunchError(
                            "No active Microsoft account".into(),
                        ));
                        return;
                    };
                    let client_id = match resolve_ms_client_id_with_config(config_client_id.as_deref()) {
                        Ok(id) => id,
                        Err(AuthError::NotConfigured) => {
                            let _ = tx.send(BackgroundEvent::LaunchError(
                                "Microsoft App Client ID is not configured. Open Accounts to complete the one-time setup.".into(),
                            ));
                            return;
                        }
                        Err(e) => {
                            let _ = tx.send(BackgroundEvent::LaunchError(e.to_string()));
                            return;
                        }
                    };
                    let (_c_tx, mut c_rx) = watch::channel(false);
                    match refresh_or_load_session(&client_id, &acc.account_key, &mut c_rx).await {
                        Ok(Some(session)) => {
                            let _ = tx.send(BackgroundEvent::LaunchReady {
                                meta,
                                paths,
                                username: session.profile.name,
                                uuid: session.profile.id,
                                access_token: session.tokens.access_token.expose().to_owned(),
                                user_type: "msa".to_owned(),
                                client_id,
                            });
                        }
                        Ok(None) => {
                            let _ = tx.send(BackgroundEvent::LaunchError(
                                "Stored Microsoft session expired. Please sign in again in Accounts."
                                    .into(),
                            ));
                        }
                        Err(e) => {
                            let _ = tx.send(BackgroundEvent::LaunchError(e.to_string()));
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(BackgroundEvent::InstallFinished(Err(e.to_string())));
                }
            }
        });
    }

    pub fn begin_microsoft_signin(&mut self) {
        if self.auth_in_progress {
            return;
        }
        if !self.config.microsoft_auth_enabled {
            self.auth_error = None;
            self.status_banner =
                "Microsoft authentication is disabled in offline-first mode.".into();
            self.push_toast(
                "Microsoft authentication is isolated and disabled in this phase.",
                ToastKind::Info,
            );
            self.ui_dirty = true;
            return;
        }
        match self.resolved_ms_client_id() {
            Ok(client_id) => {
                let tx = self.bg_tx.clone();
                let (c_tx, mut c_rx) = watch::channel(false);
                self.auth_cancel_tx = Some(c_tx);
                self.auth_in_progress = true;
                self.auth_error = None;
                self.auth_stage = Some(BrowserAuthStage::OpeningBrowser);
                self.status_banner = "Opening default browser for Microsoft sign-in...".into();
                self.ui_dirty = true;
                self.runtime.spawn(async move {
                    let tx_stage = tx.clone();
                    let res = run_browser_auth_flow(
                        &client_id,
                        open_https_url,
                        |stage| {
                            let _ = tx_stage.send(BackgroundEvent::AuthStageChanged(stage));
                        },
                        &mut c_rx,
                    )
                    .await;
                    match res {
                        Ok((account_key, sess)) => {
                            let rem = sess
                                .tokens
                                .expires_at
                                .saturating_duration_since(Instant::now())
                                .as_secs() as i64;
                            let now_unix = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs() as i64;
                            let _ = tx.send(BackgroundEvent::AuthCompleted(Ok(
                                OutpostAccountSummary {
                                    account_key,
                                    username: sess.profile.name,
                                    uuid: sess.profile.id,
                                    owns_java_edition: true,
                                    expires_at_unix: now_unix + rem,
                                },
                            )));
                        }
                        Err(e) => {
                            let _ = tx.send(BackgroundEvent::AuthCompleted(Err(e.to_string())));
                        }
                    }
                });
            }
            Err(_) => {
                if let Some(ref d) = self.diagnostics {
                    d.log_launcher(
                        "ERROR",
                        "Microsoft sign-in blocked: no valid non-placeholder Client ID found in configured, runtime, legacy, or build-time sources.",
                    );
                }
                if cfg!(debug_assertions) {
                    self.auth_error = Some(
                        "Development build: enter a valid Microsoft Entra Public Client ID (or set OUTPOST_MS_CLIENT_ID) to sign in."
                            .into(),
                    );
                    self.focused_input = FocusedInput::AccountsClientId;
                } else {
                    self.auth_error = Some(
                        "Microsoft sign-in is temporarily unavailable in this build. Please try again later."
                            .into(),
                    );
                }
                self.ui_dirty = true;
            }
        }
    }

    pub fn cancel_microsoft_signin(&mut self) {
        if let Some(tx) = self.auth_cancel_tx.take() {
            let _ = tx.send(true);
        }
        if self.auth_in_progress {
            self.auth_in_progress = false;
            self.auth_stage = None;
            self.auth_error = Some(
                "Microsoft sign-in was cancelled. Click 'Sign in with Microsoft' to try again."
                    .into(),
            );
            self.status_banner = "Microsoft sign-in cancelled.".into();
            self.push_toast("Microsoft sign-in cancelled.", ToastKind::Info);
            self.ui_dirty = true;
        }
    }

    pub fn build_diagnostic_report(&self) -> String {
        let inst = self.config.active_installation();
        let java_desc = self
            .java_runtimes
            .get(self.selected_java_idx)
            .map(|j| format!("Java {} ({})", j.major_version, j.path.display()))
            .unwrap_or_else(|| "None detected".into());
        let auth_desc = match self.accounts.active() {
            Some(a) => format!("Cached profile: {} (UUID {})", a.username, a.uuid),
            None => "No cached profile".into(),
        };
        let provider_status = self.microsoft_auth_status().label();
        let offline_status = self.offline_eligibility().summary();
        let os_desc = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);
        let logs = self
            .diagnostics
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.launcher_log_path()).ok())
            .unwrap_or_else(|| "Diagnostic logging disabled or log file empty.".into());

        format!(
            "OUTPOST Launcher Diagnostic Report\n\
             ==================================\n\
             Version: {OUTPOST_PRODUCT_NAME} v{OUTPOST_VERSION}\n\
             OS: {os_desc}\n\
             Minecraft Root: {}\n\
             Local Installed Versions: {}\n\
             Active Installation: {} ({})\n\
             Java Runtime: {java_desc}\n\
             Microsoft Provider: {provider_status}\n\
             Offline Eligibility: {offline_status}\n\
             Account State: {auth_desc}\n\
             Process State: {:?}\n\n\
             Recent Launcher Log:\n{logs}\n",
            self.mc_root_dir.display(),
            self.local_versions.len(),
            inst.name,
            inst.version_id,
            self.process.state(),
        )
    }
}

pub fn default_outpost_data_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join(".outpost");
    }
    PathBuf::from(".outpost")
}

pub fn default_minecraft_root_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join(".minecraft");
    }
    PathBuf::from(".minecraft")
}

pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(mut child) = Command::new("clip.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            return child.wait().map(|s| s.success()).unwrap_or(false);
        }
    }
    false
}

/// Reads plain text from the Windows clipboard without adding new crate dependencies.
pub fn read_from_clipboard() -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("powershell.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Get-Clipboard -Raw",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout);
        let trimmed = s.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Strips control characters and truncates pasted text to fit the remaining input capacity.
pub fn sanitize_paste_text(raw: &str, current_len: usize, max_len: usize) -> String {
    let remaining = max_len.saturating_sub(current_len);
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(remaining)
        .collect()
}

/// Formats an accurate, non-contradictory message when offline game launch has no eligible
/// identity, distinguishing standard Offline-only releases from Online-enabled or dev builds.
pub fn offline_launch_unavailable_message(
    online_mode_enabled: bool,
    dev_offline_enabled: bool,
    eligibility_summary: &str,
    eligibility_guidance: &str,
) -> String {
    if dev_offline_enabled {
        "No development Offline Profile or verified cached Microsoft account is selected. Open Accounts to select a profile.".to_owned()
    } else if !online_mode_enabled {
        "Official Minecraft launching requires a verified Microsoft identity, which will be available when Online mode launches in a future release. Local profile, version, Java, and settings management are fully available.".to_owned()
    } else {
        format!("{eligibility_summary}. {eligibility_guidance}")
    }
}

#[cfg(test)]
mod paste_tests {
    use super::{offline_launch_unavailable_message, sanitize_paste_text, LaunchReadiness};
    use outpost_launcher_core::config::LaunchMode;

    #[test]
    fn sanitize_paste_strips_controls_and_respects_max_len() {
        assert_eq!(
            sanitize_paste_text("hello\r\n\tworld!", 0, 200),
            "helloworld!"
        );
        assert_eq!(sanitize_paste_text("abcdef", 198, 200), "ab");
        assert_eq!(sanitize_paste_text("abcdef", 200, 200), "");
    }

    #[test]
    fn launch_readiness_never_reports_ready_without_required_auth_state() {
        // Offline without cached verified account or dev profile -> NOT ready
        let off_missing = LaunchReadiness::resolve(LaunchMode::Offline, false, None, false, false);
        assert_eq!(off_missing, LaunchReadiness::NeedsCachedAuthForOffline);
        assert!(!off_missing.is_ready());
        assert_eq!(off_missing.badge_label(), "Offline Active");
        assert_eq!(
            off_missing.mode_status_label(LaunchMode::Offline),
            "Mode: Offline — Active (Local Management)"
        );

        // Offline with valid cached verified Microsoft account -> Ready
        let off_cached =
            LaunchReadiness::resolve(LaunchMode::Offline, false, Some(true), true, false);
        assert_eq!(off_cached, LaunchReadiness::Ready);
        assert!(off_cached.is_ready());
        assert_eq!(off_cached.badge_label(), "Ready to Play");

        // Offline with authorized dev profile -> Ready
        let off_dev = LaunchReadiness::resolve(LaunchMode::Offline, false, None, false, true);
        assert_eq!(off_dev, LaunchReadiness::Ready);

        // Online with Microsoft auth disabled -> OnlineAuthDisabled
        let on_disabled = LaunchReadiness::resolve(LaunchMode::Online, false, None, false, false);
        assert_eq!(on_disabled, LaunchReadiness::OnlineAuthDisabled);
        assert!(on_disabled.requires_accounts_screen());

        // Online enabled but signed out -> NeedsOnlineSignIn
        let on_signed_out = LaunchReadiness::resolve(LaunchMode::Online, true, None, false, false);
        assert_eq!(on_signed_out, LaunchReadiness::NeedsOnlineSignIn);

        // Online signed in without license -> MissingMinecraftLicense
        let on_no_lic =
            LaunchReadiness::resolve(LaunchMode::Online, true, Some(false), false, false);
        assert_eq!(on_no_lic, LaunchReadiness::MissingMinecraftLicense);
        assert_eq!(on_no_lic.badge_label(), "No License");

        // Online signed in with verified license -> Ready
        let on_ready = LaunchReadiness::resolve(LaunchMode::Online, true, Some(true), true, false);
        assert_eq!(on_ready, LaunchReadiness::Ready);
    }

    #[test]
    fn offline_launch_message_never_contradicts_disabled_online_mode() {
        let std_release = offline_launch_unavailable_message(
            false,
            false,
            "Not eligible: sign in online once",
            "Authenticate online once",
        );
        assert!(std_release.contains("future release"));
        assert!(!std_release.contains("sign in online once"));

        let online_on = offline_launch_unavailable_message(
            true,
            false,
            "Not eligible: sign in online once",
            "Authenticate online once",
        );
        assert!(online_on.contains("sign in online once"));

        let dev_build = offline_launch_unavailable_message(false, true, "Not eligible", "Guidance");
        assert!(dev_build.contains("development Offline Profile"));
    }
}

pub fn open_directory_in_explorer(path: &PathBuf) -> bool {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    {
        return std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .is_ok();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub fn open_https_url(url: &str) -> bool {
    if !url.starts_with("https://") {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        return std::process::Command::new("powershell.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Start-Process -FilePath $env:OUTPOST_AUTH_URL",
            ])
            .env("OUTPOST_AUTH_URL", url)
            .spawn()
            .is_ok();
    }
    #[cfg(not(windows))]
    {
        false
    }
}
