#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

//! OUTPOST Launcher — Independent Desktop Launcher for Official Minecraft: Java Edition.

mod components;
mod focus;
mod screens;
mod state;
mod theme;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bevy::app::AppExit;
use bevy::asset::RenderAssetUsages;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::settings::{PowerPreference, RenderCreation, WgpuSettings, WgpuSettingsPriority};
use bevy::render::RenderPlugin;
use bevy::render::view::window::screenshot::{save_to_disk, Screenshot};
use bevy::window::{WindowResizeConstraints, WindowResolution};
use bevy::winit::{UpdateMode, WinitSettings};
use outpost_authentication::microsoft_oauth::validate_ms_client_id;
use outpost_launcher_core::accounts::delete_stored_credentials;
use outpost_launcher_core::config::{OutpostInstallationConfig, OutpostLauncherConfig, WindowMode};
use outpost_launcher_core::diagnostics::{
    clear_safe_diagnostic_history, read_latest_minecraft_crash_context,
};
use outpost_launcher_core::java_runtime::{
    detect_java_runtimes_with_managed, remove_managed_runtime, select_compatible_runtime,
    validate_java_compatibility,
};
use outpost_launcher_core::launch_cmd::{
    build_minecraft_jvm_command, validate_user_jvm_args, LaunchContext,
};
use outpost_launcher_core::mojang_download::delete_version_files_safely;
use outpost_launcher_core::process::GameProcessState;
use outpost_launcher_core::{analyze_crash_log, OUTPOST_PRODUCT_NAME};
use outpost_shared::OUTPOST_VERSION;

use components::{
    spawn_button, spawn_button_in, spawn_card, spawn_icon, spawn_input_field, AnimatedSpinnerDot,
    ButtonVariant, IconKind, ProgressBarFill, ProgressLabelText, ProgressPercentText, StyledButton,
    ThemePreviewCard,
};
use focus::{
    collect_focus_entries, compute_scroll_adjustment, focus_ring_color, FocusManager, FocusScope,
    FocusTarget, Focusable,
};
use state::{
    copy_to_clipboard, open_directory_in_explorer, read_from_clipboard, sanitize_paste_text,
    BackgroundEvent, ConfirmDialogKind, FocusedInput, JavaScanState, LaunchPhase, LauncherTab,
    OutpostAction, OutpostLauncherState, ToastKind, TooltipText, BG_CASTLE_PNG_BYTES,
    BG_EXPEDITION_ATLAS_BYTES, BG_PORTAL_HERO_BYTES, BG_SUNSET_PNG_BYTES, ICON_256_PNG_BYTES,
    LOGO_PNG_BYTES,
};
use theme::{metrics, ActiveTheme, OutpostFonts};

#[derive(Component)]
struct UiRootContainer;

#[derive(Component)]
struct TitleBarDragRegion;

#[derive(Component)]
struct MainScrollContainer;

#[derive(Component)]
struct MainScrollContent;

#[derive(Component)]
struct MainScrollbarTrack;

#[derive(Component)]
struct MainScrollbarThumb;

#[derive(Resource, Default)]
struct WindowChromeState {
    maximized: bool,
    scroll_y: f32,
    scrollbar_dragging: bool,
    scrollbar_drag_offset_y: f32,
    /// Optional target queued by keyboard activation (Enter/Space on a focused control).
    pending_kb_target: Option<FocusTarget>,
}

#[derive(Resource, Default)]
struct ScreenshotTour {
    dir: Option<PathBuf>,
    step: usize,
    wait_frames: u32,
}

fn parse_window_size_arg(args: &[String]) -> (u32, u32) {
    if let Some(raw) = args.windows(2).find(|w| w[0] == "--window-size") {
        let mut parts = raw[1].split(['x', 'X']);
        if let (Some(w), Some(h)) = (parts.next(), parts.next()) {
            if let (Ok(w), Ok(h)) = (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
                return (w.clamp(900, 3840), h.clamp(600, 2160));
            }
        }
    }
    (1280, 760)
}

fn is_low_spec_pc() -> bool {
    std::thread::available_parallelism()
        .map(|n| n.get() <= 4)
        .unwrap_or(true)
}

fn load_png_image(images: &mut Assets<Image>, bytes: &[u8]) -> Option<Handle<Image>> {
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = decoded.dimensions();
    let tex = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        decoded.into_raw(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    Some(images.add(tex))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--check") {
        let state = OutpostLauncherState::init();
        println!(
            "OK: {OUTPOST_PRODUCT_NAME} v{OUTPOST_VERSION} | mc_root={} | java_runtimes={}",
            state.mc_root_dir.display(),
            state.java_runtimes.len()
        );
        std::process::exit(0);
    }

    let screenshot_dir = args
        .windows(2)
        .find(|w| w[0] == "--screenshot-tour")
        .map(|w| PathBuf::from(&w[1]));
    let (win_w, win_h) = parse_window_size_arg(&args);

    let mut state = OutpostLauncherState::init_fast();
    let initial_preset = state.theme_preset();
    theme::set_active_theme(initial_preset);
    let active_theme = ActiveTheme::new(initial_preset);
    state.start_java_scan();
    state.fetch_manifest_async();

    let low_spec = is_low_spec_pc();
    if low_spec {
        state.reduced_motion = true;
    }

    App::new()
        .insert_resource(ClearColor(active_theme.palette.bg_main))
        .insert_resource(active_theme)
        .insert_resource(WindowChromeState::default())
        .insert_resource(FocusManager::default())
        .insert_resource(WinitSettings {
            focused_mode: UpdateMode::reactive_low_power(Duration::from_millis(if low_spec {
                750
            } else {
                500
            })),
            unfocused_mode: UpdateMode::reactive_low_power(Duration::from_millis(if low_spec {
                2000
            } else {
                1000
            })),
        })
        .insert_resource(ScreenshotTour {
            dir: screenshot_dir,
            step: 0,
            wait_frames: 0,
        })
        .insert_resource(state)
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: format!("OUTPOST | v{OUTPOST_VERSION}"),
                        resolution: WindowResolution::new(win_w, win_h),
                        resize_constraints: WindowResizeConstraints {
                            min_width: 900.0,
                            min_height: 600.0,
                            ..default()
                        },
                        decorations: false,
                        resizable: true,
                        ..default()
                    }),
                    ..default()
                })
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        power_preference: PowerPreference::LowPower,
                        priority: WgpuSettingsPriority::WebGPU,
                        ..default()
                    })),
                    ..default()
                }),
        )
        .add_systems(Startup, setup_outpost_shell)
        .add_systems(
            Update,
            (
                poll_background_events,
                handle_titlebar_drag,
                handle_keyboard_inputs,
                handle_button_interactions,
                handle_scroll_wheel,
                update_progress_widgets_in_place,
                animate_spinners_and_toasts,
                rebuild_ui_when_dirty,
                sync_focus_visuals_and_scroll,
                run_screenshot_tour,
                sync_winit_update_mode,
            )
                .chain(),
        )
        .run();
}

/// Switches Bevy between event-driven low-power desktop sleep when idle and
/// continuous rendering only while active animations, downloads, auth, or the tour run.
fn sync_winit_update_mode(
    state: Res<OutpostLauncherState>,
    tour: Res<ScreenshotTour>,
    mut winit: ResMut<WinitSettings>,
) {
    let active_work = state.launch_phase.is_busy()
        || state.java_download_in_progress
        || state.auth_in_progress
        || tour.dir.is_some();
    let (target_focused, target_unfocused) = if active_work {
        (
            UpdateMode::Continuous,
            UpdateMode::reactive_low_power(Duration::from_millis(100)),
        )
    } else if !state.toasts.is_empty() {
        (
            UpdateMode::reactive_low_power(Duration::from_millis(250)),
            UpdateMode::reactive_low_power(Duration::from_millis(500)),
        )
    } else {
        let low_spec = is_low_spec_pc();
        (
            UpdateMode::reactive_low_power(Duration::from_millis(if low_spec { 750 } else { 500 })),
            UpdateMode::reactive_low_power(Duration::from_millis(if low_spec {
                2000
            } else {
                1000
            })),
        )
    };
    if winit.focused_mode != target_focused || winit.unfocused_mode != target_unfocused {
        winit.focused_mode = target_focused;
        winit.unfocused_mode = target_unfocused;
    }
}

fn setup_outpost_shell(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut fonts_res: ResMut<Assets<Font>>,
    mut state: ResMut<OutpostLauncherState>,
) {
    // Disable MSAA on the 2D UI camera for dramatically better GPU fill-rate & lower VRAM on potato PCs.
    commands.spawn((Camera2d, Msaa::Off));
    let outpost_fonts = OutpostFonts::load(&mut fonts_res);
    commands.insert_resource(outpost_fonts);

    // Decode only small essential chrome icons synchronously so frame 1 paints immediately.
    state.logo_handle = load_png_image(&mut images, LOGO_PNG_BYTES);
    state.icon_handle = load_png_image(&mut images, ICON_256_PNG_BYTES);
    state.ui_dirty = true;

    // Decode large background PNGs off the main thread.
    // On potato PCs (<= 4 CPU threads), decode sequentially on a single thread and downscale
    // to 640x360 (~4.4x less VRAM & GPU bandwidth) to keep CPU/RAM spikes minimal.
    let bg_jobs: [(u8, &'static [u8]); 4] = [
        (0, BG_PORTAL_HERO_BYTES),
        (1, BG_CASTLE_PNG_BYTES),
        (2, BG_SUNSET_PNG_BYTES),
        (3, BG_EXPEDITION_ATLAS_BYTES),
    ];
    if is_low_spec_pc() {
        let tx = state.bg_tx.clone();
        std::thread::spawn(move || {
            for (slot, bytes) in bg_jobs {
                if let Ok(img) = image::load_from_memory(bytes) {
                    let resized = img.resize(
                        640,
                        360,
                        image::imageops::FilterType::Triangle,
                    );
                    let decoded = resized.to_rgba8();
                    let (width, height) = decoded.dimensions();
                    let _ = tx.send(BackgroundEvent::BackgroundImageDecoded {
                        slot,
                        width,
                        height,
                        rgba: decoded.into_raw(),
                    });
                }
            }
        });
    } else {
        for (slot, bytes) in bg_jobs {
            let tx = state.bg_tx.clone();
            std::thread::spawn(move || {
                if let Ok(img) = image::load_from_memory(bytes) {
                    let decoded = img.to_rgba8();
                    let (width, height) = decoded.dimensions();
                    let _ = tx.send(BackgroundEvent::BackgroundImageDecoded {
                        slot,
                        width,
                        height,
                        rgba: decoded.into_raw(),
                    });
                }
            });
        }
    }
}

fn poll_background_events(
    mut state: ResMut<OutpostLauncherState>,
    mut images: ResMut<Assets<Image>>,
) {
    let diag = state.diagnostics.clone();
    let prev_proc = state.process.state();
    state.process.poll(diag.as_ref());
    let curr_proc = state.process.state();
    if prev_proc != curr_proc {
        if matches!(
            curr_proc,
            GameProcessState::Exited | GameProcessState::Crashed | GameProcessState::Ready
        ) && matches!(state.launch_phase, LaunchPhase::GameRunning { .. })
        {
            state.launch_phase = LaunchPhase::ReadyToPlay;
            state.status_banner = match curr_proc {
                GameProcessState::Crashed => {
                    "Minecraft exited with an error. Check Logs & Diagnostics.".into()
                }
                _ => "Minecraft closed.".into(),
            };
        }
        state.ui_dirty = true;
    }

    let events: Vec<BackgroundEvent> = {
        let Ok(mut rx) = state.bg_rx.lock() else {
            return;
        };
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    };

    for ev in events {
        let mut mark_dirty = true;
        match ev {
            BackgroundEvent::BackgroundImageDecoded {
                slot,
                width,
                height,
                rgba,
            } => {
                let tex = Image::new(
                    Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    rgba,
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::default(),
                );
                let handle = images.add(tex);
                match slot {
                    0 => state.bg_portal_hero_handle = Some(handle),
                    1 => state.bg_castle_handle = Some(handle),
                    2 => state.bg_sunset_handle = Some(handle),
                    3 => state.bg_atlas_handle = Some(handle),
                    _ => {}
                }
            }
            BackgroundEvent::ManifestLoaded(Ok(m)) => {
                let count = m.versions.len();
                state.manifest = Some(m);
                if state.status_banner.starts_with("Ready")
                    || state.status_banner.starts_with("Fetching")
                {
                    state.status_banner =
                        format!("Loaded {count} official Mojang Minecraft versions.");
                }
            }
            BackgroundEvent::ManifestLoaded(Err(e)) => {
                if state.manifest.is_some() {
                    state.status_banner = format!(
                        "Offline mode · using cached version catalogue ({} local version(s))",
                        state.local_versions.len()
                    );
                } else {
                    state.status_banner = format!(
                        "Offline mode · {} local version(s) found",
                        state.local_versions.len()
                    );
                }
                if let Some(ref d) = state.diagnostics {
                    d.log_launcher(
                        "INFO",
                        &format!("Version manifest unavailable (offline): {e}"),
                    );
                }
            }
            BackgroundEvent::InstallProgress(p) => {
                // Only rebuild the UI tree ONCE when the progress bar first appears.
                // Subsequent progress ticks update ProgressLabelText/ProgressPercentText/ProgressBarFill
                // in place via `update_progress_widgets_in_place` so the screen NEVER flickers.
                let was_showing_progress = state.install_progress.is_some();
                let stage_lower = p.stage.to_ascii_lowercase();
                state.launch_phase = if stage_lower.contains("verif") {
                    LaunchPhase::VerifyingFiles
                } else {
                    LaunchPhase::Downloading {
                        stage: p.stage.clone(),
                        completed: p.completed_files,
                        total: p.total_files,
                        bytes: p.bytes_downloaded,
                    }
                };
                state.status_banner = format!(
                    "{} ({}/{} files, {:.1} MB)",
                    p.stage,
                    p.completed_files,
                    p.total_files,
                    p.bytes_downloaded as f64 / (1024.0 * 1024.0)
                );
                state.install_progress = Some(p);
                mark_dirty = !was_showing_progress;
            }
            BackgroundEvent::InstallFinished(Ok((meta, _paths))) => {
                state.install_progress = None;
                state.last_progress_ui_refresh = None;
                state.launch_phase = LaunchPhase::ReadyToPlay;
                let now_unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                state.config.active_installation_mut().last_verified_unix = Some(now_unix);
                state.refresh_local_versions();
                state.save_config();
                state.status_banner = format!("Verified Minecraft {} installation.", meta.id);
                state.push_toast(
                    format!("Minecraft {} verified and ready.", meta.id),
                    ToastKind::Success,
                );
            }
            BackgroundEvent::InstallFinished(Err(e)) => {
                state.install_progress = None;
                state.last_progress_ui_refresh = None;
                state.launch_phase = LaunchPhase::LaunchFailed(e.clone());
                state.status_banner = format!("Installation failed: {e}");
                state.push_toast("Installation failed or cancelled.", ToastKind::Error);
            }
            BackgroundEvent::JavaDownloadProgress(prog) => {
                let was_showing_progress = state.java_download_progress.is_some();
                state.status_banner = prog.stage.clone();
                state.java_download_progress = Some(prog);
                mark_dirty = !was_showing_progress;
            }
            BackgroundEvent::JavaScanFinished(found) => {
                state.java_scan_state = JavaScanState::Checked;
                state.java_runtimes = found;
                if state.java_runtimes.is_empty() {
                    state.selected_java_idx = 0;
                    state.status_banner = "Java is required to play this Minecraft version.".into();
                    state.push_toast(
                        "No compatible Java runtime found. Click 'Download Required Java'.",
                        ToastKind::Warning,
                    );
                } else {
                    let active_req = state
                        .required_java_for_version(&state.config.active_installation().version_id);
                    let best_idx = select_compatible_runtime(&state.java_runtimes, active_req)
                        .and_then(|best| {
                            state.java_runtimes.iter().position(|r| r.path == best.path)
                        })
                        .unwrap_or(0);
                    state.selected_java_idx = best_idx;
                    let top_path = state.java_runtimes[best_idx].path.clone();
                    let count = state.java_runtimes.len();
                    state.config.active_installation_mut().java_exe = Some(top_path);
                    state.save_config();
                    state.status_banner = format!("Detected {count} Java runtime(s).");
                    state.push_toast(
                        format!("Detected {count} Java runtime(s)."),
                        ToastKind::Success,
                    );
                }
            }
            BackgroundEvent::JavaDownloadFinished(Ok(info)) => {
                state.java_download_in_progress = false;
                state.java_download_target_major = None;
                state.java_download_progress = None;
                state.java_scan_state = JavaScanState::Checked;
                let runtimes_dir = state.runtimes_dir.clone();
                state.java_runtimes = detect_java_runtimes_with_managed(Some(&runtimes_dir));
                if let Some(idx) = state.java_runtimes.iter().position(|r| r.path == info.path) {
                    state.selected_java_idx = idx;
                }
                state.config.active_installation_mut().java_exe = Some(info.path.clone());
                state.save_config();
                state.status_banner = format!(
                    "Installed {} Java {} runtime.",
                    info.vendor, info.major_version
                );
                state.push_toast(
                    format!(
                        "Java {} runtime installed and selected.",
                        info.major_version
                    ),
                    ToastKind::Success,
                );
            }
            BackgroundEvent::JavaDownloadFinished(Err(e)) => {
                state.java_download_in_progress = false;
                state.java_download_target_major = None;
                state.java_download_progress = None;
                if let Some(ref d) = state.diagnostics {
                    d.log_launcher("ERROR", &format!("Java download failed: {e}"));
                }
                state.status_banner = format!("Java download failed: {e}");
                state.push_toast(
                    "Java download failed. Check Logs & Diagnostics.",
                    ToastKind::Error,
                );
            }
            BackgroundEvent::AuthStageChanged(stage) => {
                if state.auth_in_progress {
                    state.auth_stage = Some(stage);
                    state.status_banner = stage.label().into();
                }
            }
            BackgroundEvent::AuthCompleted(Ok(summary)) => {
                if !state.auth_in_progress {
                    continue;
                }
                state.auth_in_progress = false;
                state.auth_stage = None;
                state.auth_cancel_tx = None;
                state.auth_error = None;
                state.status_banner = format!(
                    "Signed in as {} (Minecraft Java verified).",
                    summary.username
                );
                state.push_toast(
                    format!("Signed in as {}", summary.username),
                    ToastKind::Success,
                );
                state.accounts.upsert(summary);
                state.save_accounts();
            }
            BackgroundEvent::AuthCompleted(Err(e)) => {
                if !state.auth_in_progress {
                    continue;
                }
                state.auth_in_progress = false;
                state.auth_stage = None;
                state.auth_cancel_tx = None;
                if let Some(ref d) = state.diagnostics {
                    d.log_launcher("ERROR", &format!("Microsoft authentication error: {e}"));
                }
                let lower = e.to_ascii_lowercase();
                let friendly = if lower.contains("unauthorized_client")
                    || lower.contains("not configured")
                    || lower.contains("client_id")
                {
                    "Microsoft sign-in is not configured correctly. Please try again later."
                        .to_owned()
                } else if lower.contains("timed out") {
                    "Microsoft sign-in timed out. Please try signing in again.".to_owned()
                } else if lower.contains("cancelled") {
                    "Microsoft sign-in was cancelled.".to_owned()
                } else if lower.contains("entitlement") {
                    "Your Microsoft account signed in, but it does not own Minecraft: Java Edition."
                        .to_owned()
                } else {
                    e.clone()
                };
                state.auth_error = Some(friendly.clone());
                state.status_banner = friendly;
                state.push_toast(
                    "Microsoft sign-in could not be completed.",
                    ToastKind::Error,
                );
            }
            BackgroundEvent::LaunchReady {
                meta,
                paths,
                username,
                uuid,
                access_token,
                user_type,
                client_id,
            } => {
                state.install_progress = None;
                state.launch_phase = LaunchPhase::PreparingLaunch;
                let req_java = meta.required_java_major();
                let inst = state.config.active_installation().clone();
                let java_opt = if state.config.auto_java_selection {
                    select_compatible_runtime(&state.java_runtimes, req_java)
                        .or_else(|| {
                            state
                                .java_runtimes
                                .get(state.selected_java_idx)
                                .filter(|j| validate_java_compatibility(j, req_java).is_ok())
                        })
                        .cloned()
                } else {
                    state
                        .java_runtimes
                        .get(state.selected_java_idx)
                        .filter(|j| validate_java_compatibility(j, req_java).is_ok())
                        .or_else(|| select_compatible_runtime(&state.java_runtimes, req_java))
                        .cloned()
                };

                let Some(java) = java_opt else {
                    let msg = format!(
                        "Minecraft {} requires Java {}+, which was not found.",
                        meta.id, req_java
                    );
                    state.launch_phase = LaunchPhase::LaunchFailed(msg.clone());
                    state.status_banner = msg;
                    state.push_toast(format!("Java {req_java}+ required."), ToastKind::Error);
                    continue;
                };

                let game_dir = state.active_game_dir();
                let ctx = LaunchContext {
                    meta: &meta,
                    paths: &paths,
                    java: &java,
                    game_dir: game_dir.clone(),
                    min_ram_mb: inst.min_ram_mb,
                    max_ram_mb: inst.max_ram_mb,
                    resolution: Some(inst.resolution),
                    extra_jvm_args: inst.jvm_args.clone(),
                    username,
                    uuid,
                    access_token,
                    user_type,
                    client_id,
                };
                let diag = state.diagnostics.clone();
                state.launch_phase = LaunchPhase::Launching;
                match build_minecraft_jvm_command(&ctx) {
                    Ok(cmd) => match state.process.launch_official_minecraft(
                        &cmd,
                        &game_dir,
                        &meta.id,
                        diag.as_ref(),
                    ) {
                        Ok(pid) => {
                            state.launch_phase = LaunchPhase::GameRunning { pid: Some(pid) };
                            state.status_banner =
                                format!("Minecraft {} running (PID {pid})", meta.id);
                            state.push_toast(
                                format!("Launched Minecraft {}", meta.id),
                                ToastKind::Success,
                            );
                        }
                        Err(e) => {
                            let msg = format!("Failed to launch Minecraft: {e}");
                            state.launch_phase = LaunchPhase::LaunchFailed(msg.clone());
                            state.status_banner = msg;
                        }
                    },
                    Err(e) => {
                        let msg = format!("Launch validation error: {e}");
                        state.launch_phase = LaunchPhase::LaunchFailed(msg.clone());
                        state.status_banner = msg;
                    }
                }
            }
            BackgroundEvent::LaunchError(e) => {
                state.install_progress = None;
                state.last_progress_ui_refresh = None;
                state.launch_phase = LaunchPhase::LaunchFailed(e.clone());
                state.status_banner = format!("Launch error: {e}");
                state.push_toast("Launch failed.", ToastKind::Error);
            }
        }
        if mark_dirty {
            state.ui_dirty = true;
        }
    }
}

fn handle_titlebar_drag(
    mouse: Res<ButtonInput<MouseButton>>,
    drag_q: Query<&Interaction, With<TitleBarDragRegion>>,
    mut windows: Query<&mut Window>,
) {
    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }
    for interaction in &drag_q {
        if matches!(interaction, Interaction::Pressed) {
            if let Ok(mut win) = windows.single_mut() {
                win.start_drag_move();
            }
        }
    }
}

fn update_progress_widgets_in_place(
    state: Res<OutpostLauncherState>,
    mut label_q: Query<
        &mut Text,
        (
            With<ProgressLabelText>,
            Without<ProgressPercentText>,
            Without<ProgressBarFill>,
        ),
    >,
    mut pct_q: Query<
        &mut Text,
        (
            With<ProgressPercentText>,
            Without<ProgressLabelText>,
            Without<ProgressBarFill>,
        ),
    >,
    mut fill_q: Query<&mut Node, With<ProgressBarFill>>,
) {
    let (label, frac) = if let Some(ref prog) = state.install_progress {
        let f = if prog.total_files > 0 {
            prog.completed_files as f32 / prog.total_files as f32
        } else {
            0.15
        };
        let mb = prog.bytes_downloaded as f64 / (1024.0 * 1024.0);
        (
            format!(
                "{} ({}/{} files · {:.1} MB)",
                prog.stage, prog.completed_files, prog.total_files, mb
            ),
            f.clamp(0.0, 1.0),
        )
    } else if let Some(ref jprog) = state.java_download_progress {
        let f = match jprog.total_bytes {
            Some(total) if total > 0 => jprog.bytes_downloaded as f32 / total as f32,
            _ => 0.25,
        };
        let mb = jprog.bytes_downloaded as f64 / (1024.0 * 1024.0);
        (format!("{} ({:.1} MB)", jprog.stage, mb), f.clamp(0.0, 1.0))
    } else {
        return;
    };

    let pct_str = format!("{:.0}%", frac * 100.0);
    for mut txt in &mut label_q {
        if txt.0 != label {
            txt.0 = label.clone();
        }
    }
    for mut txt in &mut pct_q {
        if txt.0 != pct_str {
            txt.0 = pct_str.clone();
        }
    }
    for mut node in &mut fill_q {
        node.width = Val::Percent(frac * 100.0);
    }
}

fn handle_scroll_wheel(
    mouse: Res<ButtonInput<MouseButton>>,
    active_theme: Res<ActiveTheme>,
    windows: Query<&Window>,
    mut wheel_ev: MessageReader<MouseWheel>,
    mut chrome: ResMut<WindowChromeState>,
    container_q: Query<
        &ComputedNode,
        (
            With<MainScrollContainer>,
            Without<MainScrollContent>,
            Without<MainScrollbarTrack>,
            Without<MainScrollbarThumb>,
        ),
    >,
    mut content_q: Query<
        (&mut Node, &ComputedNode),
        (
            With<MainScrollContent>,
            Without<MainScrollContainer>,
            Without<MainScrollbarTrack>,
            Without<MainScrollbarThumb>,
        ),
    >,
    mut track_q: Query<
        (&mut Node, &Interaction),
        (
            With<MainScrollbarTrack>,
            Without<MainScrollContainer>,
            Without<MainScrollContent>,
            Without<MainScrollbarThumb>,
        ),
    >,
    mut thumb_q: Query<
        (
            &mut Node,
            &mut BackgroundColor,
            &mut Visibility,
            &Interaction,
        ),
        (
            With<MainScrollbarThumb>,
            Without<MainScrollContainer>,
            Without<MainScrollContent>,
            Without<MainScrollbarTrack>,
        ),
    >,
) {
    let mut delta_y = 0.0;
    for ev in wheel_ev.read() {
        delta_y -= match ev.unit {
            MouseScrollUnit::Line => ev.y * 48.0,
            MouseScrollUnit::Pixel => ev.y,
        };
    }

    let cursor_y = windows
        .single()
        .ok()
        .and_then(|w| w.cursor_position())
        .map(|p| p.y);
    let left_just_pressed = mouse.just_pressed(MouseButton::Left);
    let left_pressed = mouse.pressed(MouseButton::Left);

    if !left_pressed {
        chrome.scrollbar_dragging = false;
    }

    let Ok(container_computed) = container_q.single() else {
        return;
    };
    let Ok((mut content_node, content_computed)) = content_q.single_mut() else {
        return;
    };

    let inv = container_computed.inverse_scale_factor();
    let viewport_h = (container_computed.size().y * inv).max(1.0);
    let content_inv = content_computed.inverse_scale_factor();
    let content_h = (content_computed.size().y * content_inv).max(0.0);
    // Avoid clobbering scroll_y on the first frame right after a UI rebuild before layout computes.
    if content_h < 1.0 {
        return;
    }
    let max_scroll = (content_h - viewport_h).max(0.0);
    let has_overflow = max_scroll > 2.0;

    let track_h = viewport_h;
    let thumb_h = if has_overflow {
        ((viewport_h / content_h.max(viewport_h)) * track_h).clamp(36.0, (track_h - 6.0).max(36.0))
    } else {
        track_h
    };
    let usable_track = (track_h - thumb_h).max(1.0);

    let thumb_hovered = thumb_q
        .iter()
        .any(|(_, _, _, i)| matches!(i, Interaction::Hovered | Interaction::Pressed));
    let track_hovered = track_q
        .iter()
        .any(|(_, i)| matches!(i, Interaction::Hovered | Interaction::Pressed));

    if has_overflow {
        if left_just_pressed && thumb_hovered {
            chrome.scrollbar_dragging = true;
            let current_thumb_top = (chrome.scroll_y / max_scroll) * usable_track;
            chrome.scrollbar_drag_offset_y = cursor_y.unwrap_or(0.0) - current_thumb_top;
        } else if left_just_pressed && track_hovered && !thumb_hovered {
            if let Some(cy) = cursor_y {
                let local_y =
                    (cy - metrics::TITLEBAR_HEIGHT - thumb_h * 0.5).clamp(0.0, usable_track);
                chrome.scroll_y = (local_y / usable_track) * max_scroll;
            }
        }

        if chrome.scrollbar_dragging && left_pressed {
            if let Some(cy) = cursor_y {
                let target_top = (cy - chrome.scrollbar_drag_offset_y).clamp(0.0, usable_track);
                chrome.scroll_y = (target_top / usable_track) * max_scroll;
            }
        } else if delta_y.abs() > 0.01 {
            chrome.scroll_y = (chrome.scroll_y + delta_y).clamp(0.0, max_scroll);
        } else {
            chrome.scroll_y = chrome.scroll_y.clamp(0.0, max_scroll);
        }
    } else {
        chrome.scroll_y = 0.0;
        chrome.scrollbar_dragging = false;
    }

    // Move the actual content node directly only when it changed (avoids per-frame dirty flags).
    let target_top = Val::Px(-chrome.scroll_y);
    if content_node.top != target_top {
        content_node.top = target_top;
    }

    // Update visible scrollbar track & thumb geometry in place only when changed.
    for (mut tnode, _) in &mut track_q {
        if tnode.display != Display::Flex {
            tnode.display = Display::Flex;
        }
    }
    let thumb_top = if has_overflow {
        (chrome.scroll_y / max_scroll) * usable_track
    } else {
        0.0
    };
    let target_vis = if has_overflow {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    let target_thumb_h = Val::Px(thumb_h);
    let target_thumb_top = Val::Px(thumb_top);
    for (mut thnode, mut bg, mut vis, interaction) in &mut thumb_q {
        if *vis != target_vis {
            *vis = target_vis;
        }
        if thnode.height != target_thumb_h {
            thnode.height = target_thumb_h;
        }
        if thnode.top != target_thumb_top {
            thnode.top = target_thumb_top;
        }
        let target_bg = if chrome.scrollbar_dragging {
            active_theme.palette.accent_primary
        } else if matches!(interaction, Interaction::Hovered | Interaction::Pressed) {
            active_theme.palette.text_main.with_alpha(0.9)
        } else {
            active_theme.palette.text_secondary.with_alpha(0.75)
        };
        if bg.0 != target_bg {
            bg.0 = target_bg;
        }
    }
}

fn handle_button_interactions(
    mouse: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<OutpostLauncherState>,
    mut chrome: ResMut<WindowChromeState>,
    mut focus: ResMut<FocusManager>,
    mut active_theme: ResMut<ActiveTheme>,
    mut clear_color: ResMut<ClearColor>,
    mut windows: Query<&mut Window>,
    mut exit_writer: MessageWriter<AppExit>,
    root_q: Query<Entity, With<UiRootContainer>>,
    children_q: Query<&Children>,
    focus_node_q: Query<(
        &Focusable,
        &OutpostAction,
        Option<&Node>,
        Option<&Visibility>,
    )>,
    hidden_q: Query<(Option<&Node>, Option<&Visibility>)>,
    mut q: Query<(
        Entity,
        &Interaction,
        &OutpostAction,
        Option<&StyledButton>,
        Option<&ThemePreviewCard>,
        Option<&TooltipText>,
        Option<&Focusable>,
        &mut BackgroundColor,
        Option<&mut BorderColor>,
    )>,
) {
    let clicked = mouse.just_pressed(MouseButton::Left);
    let mut new_tooltip: Option<String> = None;
    let kb_target = chrome.pending_kb_target.take();
    let active_scope =
        FocusManager::active_scope(state.confirm_dialog.is_some(), state.create_modal.open);
    let entries_snapshot = if kb_target.is_some() || clicked {
        let roots: Vec<Entity> = root_q.iter().collect();
        collect_focus_entries(&roots, active_scope, &children_q, &focus_node_q, &hidden_q)
    } else {
        Vec::new()
    };
    let kb_entity = kb_target.as_ref().and_then(|target| {
        entries_snapshot
            .iter()
            .find(|e| e.is_focusable(active_scope) && &e.target == target)
            .map(|e| e.entity)
    });

    for (
        entity,
        interaction,
        action,
        styled,
        preview_card,
        tooltip,
        focusable,
        mut bg,
        mut border,
    ) in &mut q
    {
        let hovered = matches!(interaction, Interaction::Hovered | Interaction::Pressed);
        let pressed = matches!(interaction, Interaction::Pressed);
        let disabled =
            styled.map(|s| s.disabled).unwrap_or(false) || focusable.is_some_and(|f| f.disabled);
        let in_active_scope = focusable.is_none_or(|f| f.scope == active_scope);
        if hovered && in_active_scope {
            if let Some(tip) = tooltip {
                new_tooltip = Some(tip.0.clone());
            }
        }

        if let Some(sb) = styled {
            let p = active_theme.palette;
            let (target_bg, target_border) = if sb.disabled {
                (p.surface_primary, Some(p.border_subtle))
            } else {
                match sb.variant {
                    ButtonVariant::Primary => {
                        if pressed && in_active_scope {
                            (p.accent_primary.darker(0.12), Some(p.accent_primary))
                        } else if hovered && in_active_scope {
                            (p.accent_hover, Some(p.accent_hover))
                        } else {
                            (p.accent_primary, Some(p.accent_hover))
                        }
                    }
                    ButtonVariant::Secondary => {
                        if pressed && in_active_scope {
                            (p.surface_primary, Some(p.accent_primary))
                        } else if hovered && in_active_scope {
                            (p.surface_elevated.lighter(0.08), Some(p.border_strong))
                        } else {
                            (p.surface_elevated, Some(p.border_subtle))
                        }
                    }
                    ButtonVariant::Danger => {
                        if pressed && in_active_scope {
                            (p.error_hover.with_alpha(0.32), Some(p.error))
                        } else if hovered && in_active_scope {
                            (p.error_hover.with_alpha(0.24), Some(p.error))
                        } else {
                            (p.error_bg, Some(p.error.with_alpha(0.55)))
                        }
                    }
                    ButtonVariant::Ghost => {
                        if pressed && in_active_scope {
                            (p.accent_subtle_bg, None)
                        } else if hovered && in_active_scope {
                            (p.surface_elevated, None)
                        } else {
                            (Color::NONE, None)
                        }
                    }
                }
            };
            if bg.0 != target_bg {
                bg.0 = target_bg;
            }
            if let (Some(c), Some(ref mut bc)) = (target_border, &mut border) {
                let want = BorderColor::all(c);
                if *bc.as_ref() != want {
                    **bc = want;
                }
            }
        } else if let Some(card) = preview_card {
            let target_bg = if (pressed || hovered) && in_active_scope {
                card.surface_elevated
            } else {
                card.surface_primary
            };
            if bg.0 != target_bg {
                bg.0 = target_bg;
            }
            if let Some(ref mut bc) = border {
                let c = if card.selected {
                    if hovered && in_active_scope {
                        card.accent_hover
                    } else {
                        card.accent_primary
                    }
                } else if pressed && in_active_scope {
                    card.accent_primary
                } else if hovered && in_active_scope {
                    card.border_strong
                } else {
                    card.border_subtle
                };
                let target_bc = BorderColor::all(c);
                if *bc.as_ref() != target_bc {
                    **bc = target_bc;
                }
            }
        }

        let activated_by_kb = kb_entity == Some(entity);
        let activated_by_mouse = in_active_scope && hovered && clicked;
        if disabled || (!activated_by_kb && !activated_by_mouse) {
            continue;
        }
        if activated_by_mouse {
            // Clicking a non-input control blurs any active text input.
            if !matches!(action, OutpostAction::FocusInput(_))
                && state.focused_input != FocusedInput::None
                && active_scope == FocusScope::Main
            {
                state.focused_input = FocusedInput::None;
            }
            // Keep focus manager synced on mouse clicks (including exact occurrence for
            // duplicate actions and text inputs so no stale Outline lingers on another control).
            if let Some(entry) = entries_snapshot.iter().find(|e| e.entity == entity) {
                focus.current = Some(entry.target.clone());
            }
        }

        match action {
            OutpostAction::WindowMinimize => {
                if let Ok(mut w) = windows.single_mut() {
                    w.set_minimized(true);
                }
            }
            OutpostAction::WindowMaximizeToggle => {
                if let Ok(mut w) = windows.single_mut() {
                    chrome.maximized = !chrome.maximized;
                    w.set_maximized(chrome.maximized);
                    state.ui_dirty = true;
                }
            }
            OutpostAction::WindowClose => {
                exit_writer.write(AppExit::Success);
            }
            OutpostAction::ToggleSidebar => {
                state.sidebar_collapsed = !state.sidebar_collapsed;
                state.ui_dirty = true;
            }
            OutpostAction::SwitchTab(tab) => {
                state.active_tab = *tab;
                state.focused_input = FocusedInput::None;
                chrome.scroll_y = 0.0;
                state.ui_dirty = true;
            }
            OutpostAction::PlayOrInstall => {
                if state.process.state() == GameProcessState::Running {
                    state.status_banner = "Minecraft is already running.".into();
                } else {
                    state.start_install_or_launch(true);
                }
            }
            OutpostAction::SetLaunchMode(mode) => {
                if *mode == outpost_launcher_core::config::LaunchMode::Online
                    && !state.online_mode_available()
                {
                    state.status_banner = "Online mode is coming in a future release.".into();
                    state.push_toast("Online mode is not available yet.", ToastKind::Info);
                    continue;
                }
                state.config.launch_mode = *mode;
                // Clear stale failure banners from the previously selected mode.
                if matches!(state.launch_phase, LaunchPhase::LaunchFailed(_)) {
                    state.launch_phase = LaunchPhase::ReadyToPlay;
                }
                let readiness = state.launch_readiness();
                state.status_banner = readiness.mode_status_label(*mode);
                state.save_config();
                state.push_toast(
                    format!("Switched to {} mode.", mode.label()),
                    ToastKind::Info,
                );
            }
            OutpostAction::SetHomeViewMode(view) => {
                state.home_view_mode = *view;
                state.ui_dirty = true;
            }
            OutpostAction::CancelInstall => {
                state.cancel_flag.store(true, Ordering::Relaxed);
                state.status_banner = "Cancelling active operation...".into();
                state.ui_dirty = true;
            }
            OutpostAction::StopGame => {
                let diag = state.diagnostics.clone();
                let _ = state
                    .process
                    .request_graceful_shutdown(Duration::from_secs(3), diag.as_ref());
                state.status_banner = "Requested Minecraft shutdown.".into();
                state.push_toast("Requested Minecraft shutdown.", ToastKind::Info);
            }
            OutpostAction::DismissWelcome => {
                state.config.welcome_dismissed = true;
                state.save_config();
            }
            OutpostAction::StartMicrosoftSignIn => {
                state.begin_microsoft_signin();
            }
            OutpostAction::CancelMicrosoftSignIn => {
                state.cancel_microsoft_signin();
            }
            OutpostAction::SaveMsClientId => {
                if !cfg!(debug_assertions) {
                    continue;
                }
                let trimmed = state.accounts_client_id_input.trim().to_owned();
                if trimmed.is_empty() {
                    state.config.ms_client_id = None;
                    state.save_config();
                    state.push_toast("Cleared saved Microsoft Client ID.", ToastKind::Info);
                } else {
                    match validate_ms_client_id(&trimmed) {
                        Ok(valid) => {
                            state.config.ms_client_id = Some(valid.clone());
                            state.accounts_client_id_input = valid;
                            state.auth_error = None;
                            state.focused_input = FocusedInput::None;
                            state.save_config();
                            state.push_toast(
                                "Saved Microsoft Client ID. Click 'Sign in with Microsoft' to continue.",
                                ToastKind::Success,
                            );
                        }
                        Err(_) => {
                            if let Some(ref d) = state.diagnostics {
                                d.log_launcher(
                                    "WARN",
                                    "Rejected invalid or placeholder Microsoft Client ID input.",
                                );
                            }
                            state.auth_error = Some(
                                "Please enter a valid Microsoft Entra Application (Client) ID (GUID format). Placeholder values are not allowed."
                                    .into(),
                            );
                            state.push_toast(
                                "Invalid or placeholder Client ID rejected.",
                                ToastKind::Error,
                            );
                        }
                    }
                }
            }
            OutpostAction::SwitchAccount(key) => {
                if state.accounts.switch_active(key) {
                    state.save_accounts();
                    state.push_toast("Switched active Microsoft account.", ToastKind::Success);
                }
            }
            OutpostAction::RequestRemoveAccount(key) => {
                if let Some(acc) = state
                    .accounts
                    .accounts
                    .iter()
                    .find(|a| &a.account_key == key)
                {
                    state.confirm_dialog = Some(ConfirmDialogKind::RemoveAccount {
                        key: acc.account_key.clone(),
                        username: acc.username.clone(),
                    });
                    state.ui_dirty = true;
                }
            }
            OutpostAction::CreateOfflineProfile => {
                if !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled() {
                    let msg =
                        outpost_launcher_core::offline_profiles::DEV_OFFLINE_PROFILES_DISABLED_MSG
                            .to_owned();
                    state.offline_profile_error = Some(msg.clone());
                    state.push_toast(msg, ToastKind::Warning);
                    state.ui_dirty = true;
                    return;
                }
                let candidate = state.offline_username_input.clone();
                match state.offline_profiles.create(&candidate) {
                    Ok(profile) => {
                        state.offline_username_input.clear();
                        state.offline_profile_error = None;
                        state.focused_input = FocusedInput::None;
                        state.config.launch_mode =
                            outpost_launcher_core::config::LaunchMode::Offline;
                        state.save_offline_profiles();
                        state.save_config();
                        state.status_banner = format!(
                            "Active offline profile: {} (offline-mode servers only)",
                            profile.username
                        );
                        state.push_toast(
                            format!("Created Offline Profile '{}'.", profile.username),
                            ToastKind::Success,
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        state.offline_profile_error = Some(msg.clone());
                        state.push_toast(msg, ToastKind::Warning);
                        state.ui_dirty = true;
                    }
                }
            }
            OutpostAction::SelectOfflineProfile(id) => {
                if !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled() {
                    state.push_toast(
                        outpost_launcher_core::offline_profiles::DEV_OFFLINE_PROFILES_DISABLED_MSG,
                        ToastKind::Warning,
                    );
                    state.ui_dirty = true;
                    return;
                }
                match state.offline_profiles.switch_active(*id) {
                    Ok(profile) => {
                        let name = profile.username.clone();
                        state.offline_profile_error = None;
                        state.save_offline_profiles();
                        state.status_banner = format!("Switched to Offline Profile '{name}'.");
                        state.push_toast(
                            format!("Selected Offline Profile '{name}'."),
                            ToastKind::Info,
                        );
                    }
                    Err(e) => {
                        state.push_toast(e.to_string(), ToastKind::Error);
                    }
                }
            }
            OutpostAction::RenameOfflineProfile(id) => {
                if !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled() {
                    let msg =
                        outpost_launcher_core::offline_profiles::DEV_OFFLINE_PROFILES_DISABLED_MSG
                            .to_owned();
                    state.offline_profile_error = Some(msg.clone());
                    state.push_toast(msg, ToastKind::Warning);
                    state.ui_dirty = true;
                    return;
                }
                let new_name = state.offline_username_input.clone();
                match state.offline_profiles.rename(*id, &new_name) {
                    Ok(profile) => {
                        state.offline_username_input.clear();
                        state.offline_profile_error = None;
                        state.focused_input = FocusedInput::None;
                        state.save_offline_profiles();
                        state.push_toast(
                            format!("Renamed Offline Profile to '{}'.", profile.username),
                            ToastKind::Success,
                        );
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        state.offline_profile_error = Some(msg.clone());
                        state.push_toast(msg, ToastKind::Warning);
                        state.ui_dirty = true;
                    }
                }
            }
            OutpostAction::RequestDeleteOfflineProfile(id) => {
                if !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled() {
                    state.push_toast(
                        outpost_launcher_core::offline_profiles::DEV_OFFLINE_PROFILES_DISABLED_MSG,
                        ToastKind::Warning,
                    );
                    return;
                }
                if let Some(p) = state.offline_profiles.profiles.iter().find(|p| p.id == *id) {
                    state.confirm_dialog = Some(ConfirmDialogKind::DeleteOfflineProfile {
                        id: p.id,
                        username: p.username.clone(),
                    });
                    state.ui_dirty = true;
                }
            }
            OutpostAction::FetchManifest => {
                state.status_banner = "Fetching official Mojang version manifest...".into();
                state.fetch_manifest_async();
                state.ui_dirty = true;
            }
            OutpostAction::SelectInstallation(id) => {
                if state.config.installations.iter().any(|i| i.id == *id) {
                    state.config.active_installation_id = *id;
                    state.sync_installation_inputs();
                    state.save_config();
                    state.push_toast("Switched active installation.", ToastKind::Info);
                }
            }
            OutpostAction::InstallSelectedVersion => {
                state.start_install_or_launch(false);
            }
            OutpostAction::VerifyOrRepairInstallation(id) => {
                if state.config.installations.iter().any(|i| i.id == *id) {
                    state.config.active_installation_id = *id;
                    state.sync_installation_inputs();
                    state.save_config();
                    state.start_install_or_launch(false);
                }
            }
            OutpostAction::SetVersionCategory(cat) => {
                state.version_category = *cat;
                state.version_show_limit = 60;
                state.ui_dirty = true;
            }
            OutpostAction::LoadMoreVersions => {
                state.version_show_limit += 100;
                state.ui_dirty = true;
            }
            OutpostAction::OpenCreateInstallModal => {
                let default_ver = state.latest_release_id().to_owned();
                let ver = if default_ver.starts_with("Unavailable") {
                    "1.21.4".to_owned()
                } else {
                    default_ver
                };
                state.create_modal.open = true;
                state.create_modal.name =
                    format!("Profile {}", state.config.installations.len() + 1);
                state.create_modal.version_id = ver;
                state.focused_input = FocusedInput::ModalInstallName;
                state.ui_dirty = true;
            }
            OutpostAction::CloseCreateInstallModal => {
                state.create_modal.open = false;
                state.focused_input = FocusedInput::None;
                state.ui_dirty = true;
            }
            OutpostAction::ModalCycleVersion => {
                if let Some(ref m) = state.manifest {
                    let list = m.filtered(state.config.show_snapshots);
                    if !list.is_empty() {
                        let idx = list
                            .iter()
                            .position(|v| v.id == state.create_modal.version_id)
                            .unwrap_or(0);
                        state.create_modal.version_id = list[(idx + 1) % list.len()].id.clone();
                        state.ui_dirty = true;
                    }
                }
            }
            OutpostAction::ConfirmCreateInstall => {
                let name = state.create_modal.name.trim().to_owned();
                if name.is_empty() {
                    state.push_toast("Installation name cannot be empty.", ToastKind::Warning);
                } else {
                    let mut inst = OutpostInstallationConfig::default_installation(
                        state.create_modal.version_id.clone(),
                    );
                    inst.name = name;
                    state.config.active_installation_id = inst.id;
                    state.config.installations.push(inst);
                    state.create_modal.open = false;
                    state.focused_input = FocusedInput::None;
                    state.sync_installation_inputs();
                    state.save_config();
                    state.push_toast("Created new installation.", ToastKind::Success);
                }
            }
            OutpostAction::DuplicateInstallation(id) => {
                if let Some(src) = state
                    .config
                    .installations
                    .iter()
                    .find(|i| i.id == *id)
                    .cloned()
                {
                    let mut copy = src;
                    copy.id = uuid::Uuid::new_v4();
                    copy.name = format!("{} (Copy)", copy.name);
                    let new_name = copy.name.clone();
                    state.config.active_installation_id = copy.id;
                    state.config.installations.push(copy);
                    state.sync_installation_inputs();
                    state.save_config();
                    state.push_toast(format!("Duplicated '{new_name}'."), ToastKind::Success);
                }
            }
            OutpostAction::RequestDeleteInstallation(id) => {
                if state.config.installations.len() > 1 {
                    if let Some(inst) = state.config.installations.iter().find(|i| i.id == *id) {
                        state.confirm_dialog = Some(ConfirmDialogKind::DeleteInstallation {
                            id: inst.id,
                            name: inst.name.clone(),
                        });
                        state.ui_dirty = true;
                    }
                }
            }
            OutpostAction::SelectManifestVersion(ver_id) => {
                state.config.active_installation_mut().version_id = ver_id.clone();
                state.save_config();
                state.push_toast(
                    format!("Active version set to {ver_id}."),
                    ToastKind::Success,
                );
            }
            OutpostAction::ConfirmDialogAccept => {
                if let Some(dialog) = state.confirm_dialog.take() {
                    match dialog {
                        ConfirmDialogKind::DeleteInstallation { id, name } => {
                            if state.config.installations.len() > 1 {
                                let removed_ver = state
                                    .config
                                    .installations
                                    .iter()
                                    .find(|i| i.id == id)
                                    .map(|i| i.version_id.clone());
                                state.config.installations.retain(|i| i.id != id);
                                if state.config.active_installation_id == id {
                                    state.config.active_installation_id =
                                        state.config.installations[0].id;
                                }
                                // Only delete version-specific files if no other installation uses that version_id
                                if let Some(ver) = removed_ver {
                                    if !state
                                        .config
                                        .installations
                                        .iter()
                                        .any(|i| i.version_id == ver)
                                    {
                                        let _ =
                                            delete_version_files_safely(&state.mc_root_dir, &ver);
                                    }
                                }
                                state.sync_installation_inputs();
                                state.save_config();
                                state.push_toast(format!("Deleted '{name}'."), ToastKind::Info);
                            }
                        }
                        ConfirmDialogKind::RemoveAccount { key, username } => {
                            let _ = delete_stored_credentials(&key);
                            state.accounts.remove(&key);
                            state.save_accounts();
                            state.push_toast(
                                format!("Removed account {username}."),
                                ToastKind::Info,
                            );
                        }
                        ConfirmDialogKind::DeleteOfflineProfile { id, username } => {
                            if !outpost_launcher_core::offline_profiles::dev_offline_profiles_enabled() {
                                state.push_toast(
                                    outpost_launcher_core::offline_profiles::DEV_OFFLINE_PROFILES_DISABLED_MSG,
                                    ToastKind::Warning,
                                );
                            } else {
                                let _ = state.offline_profiles.delete(id);
                                state.save_offline_profiles();
                                state.push_toast(
                                    format!("Deleted Offline Profile '{username}'."),
                                    ToastKind::Info,
                                );
                            }
                        }
                        ConfirmDialogKind::RemoveManagedJava { path, major } => {
                            let runtimes_dir = state.runtimes_dir.clone();
                            match remove_managed_runtime(&runtimes_dir, &path) {
                                Ok(()) => {
                                    state.java_runtimes =
                                        detect_java_runtimes_with_managed(Some(&runtimes_dir));
                                    state.selected_java_idx = 0;
                                    if state.config.active_installation().java_exe.as_ref()
                                        == Some(&path)
                                    {
                                        state.config.active_installation_mut().java_exe =
                                            state.java_runtimes.first().map(|r| r.path.clone());
                                    }
                                    state.save_config();
                                    state.push_toast(
                                        format!("Removed OUTPOST-managed Java {major} runtime."),
                                        ToastKind::Info,
                                    );
                                }
                                Err(e) => {
                                    state.push_toast(e.to_string(), ToastKind::Error);
                                }
                            }
                        }
                        ConfirmDialogKind::ResetSettings => {
                            let kept_accounts = state.config.ms_client_id.clone();
                            let kept_installs = state.config.installations.clone();
                            let kept_active = state.config.active_installation_id;
                            state.config = OutpostLauncherConfig {
                                ms_client_id: kept_accounts,
                                installations: kept_installs,
                                active_installation_id: kept_active,
                                ..OutpostLauncherConfig::default()
                            };
                            let preset = state.theme_preset();
                            active_theme.set(preset);
                            *clear_color = ClearColor(active_theme.palette.bg_main);
                            theme::set_active_theme(preset);
                            state.sync_installation_inputs();
                            state.save_config();
                            state.ui_dirty = true;
                            state.push_toast(
                                "Launcher settings reset to defaults.",
                                ToastKind::Success,
                            );
                        }
                    }
                }
            }
            OutpostAction::ConfirmDialogCancel => {
                state.confirm_dialog = None;
                state.ui_dirty = true;
            }
            OutpostAction::DetectJavaRuntimes => {
                state.start_java_scan();
            }
            OutpostAction::ToggleAutoJava => {
                state.config.auto_java_selection = !state.config.auto_java_selection;
                state.save_config();
            }
            OutpostAction::DownloadRequiredJava(major) => {
                state.start_java_download(*major);
            }
            OutpostAction::CancelJavaDownload => {
                state.java_download_cancel.store(true, Ordering::Relaxed);
                state.java_download_in_progress = false;
                state.java_download_target_major = None;
                state.java_download_progress = None;
                state.status_banner = "Java download cancelled.".into();
                state.ui_dirty = true;
            }
            OutpostAction::RequestRemoveManagedJava(path, major) => {
                state.confirm_dialog = Some(ConfirmDialogKind::RemoveManagedJava {
                    path: path.clone(),
                    major: *major,
                });
                state.ui_dirty = true;
            }
            OutpostAction::SetThemePreset(id) => {
                state.config.theme_preset = Some(id.clone());
                let preset = state.theme_preset();
                active_theme.set(preset);
                *clear_color = ClearColor(active_theme.palette.bg_main);
                theme::set_active_theme(preset);
                state.save_config();
                state.ui_dirty = true;
                state.push_toast(format!("Theme set to {}", preset.label()), ToastKind::Info);
            }
            OutpostAction::ToggleSubtleTextures => {
                state.config.subtle_textures = !state.config.subtle_textures;
                state.save_config();
            }
            OutpostAction::RequestResetSettings => {
                state.confirm_dialog = Some(ConfirmDialogKind::ResetSettings);
                state.ui_dirty = true;
            }
            OutpostAction::ClearDownloadCache => {
                let logs_dir = state
                    .config_dir
                    .parent()
                    .unwrap_or(&state.config_dir)
                    .join("logs");
                let _ = clear_safe_diagnostic_history(&logs_dir);
                state.push_toast(
                    "Cleared archived diagnostic logs (installed versions preserved).",
                    ToastKind::Info,
                );
            }
            OutpostAction::CycleJavaRuntime => {
                if !state.java_runtimes.is_empty() {
                    state.selected_java_idx =
                        (state.selected_java_idx + 1) % state.java_runtimes.len();
                    let path = state.java_runtimes[state.selected_java_idx].path.clone();
                    state.config.active_installation_mut().java_exe = Some(path);
                    state.save_config();
                }
            }
            OutpostAction::RamDown => {
                let inst = state.config.active_installation_mut();
                inst.max_ram_mb = inst.max_ram_mb.saturating_sub(512).max(inst.min_ram_mb);
                state.save_config();
            }
            OutpostAction::RamUp => {
                let inst = state.config.active_installation_mut();
                inst.max_ram_mb = (inst.max_ram_mb + 512).min(16_384);
                state.save_config();
            }
            OutpostAction::SetRamPreset(mb) => {
                let new_max = {
                    let inst = state.config.active_installation_mut();
                    inst.max_ram_mb = (*mb).max(inst.min_ram_mb);
                    inst.max_ram_mb
                };
                state.save_config();
                state.push_toast(format!("Max RAM set to {new_max} MB."), ToastKind::Success);
            }
            OutpostAction::ToggleSnapshots => {
                state.config.show_snapshots = !state.config.show_snapshots;
                state.save_config();
            }
            OutpostAction::CycleWindowMode => {
                state.config.window_mode = match state.config.window_mode {
                    WindowMode::Windowed => WindowMode::Borderless,
                    WindowMode::Borderless => WindowMode::Maximized,
                    WindowMode::Maximized => WindowMode::Windowed,
                };
                state.save_config();
            }
            OutpostAction::SetResolutionPreset(w, h) => {
                state.config.active_installation_mut().resolution = (*w, *h);
                state.save_config();
                state.push_toast(
                    format!("Game resolution set to {w}x{h}."),
                    ToastKind::Success,
                );
            }
            OutpostAction::ToggleDiagnostics => {
                state.config.diagnostic_logging = !state.config.diagnostic_logging;
                state.save_config();
            }
            OutpostAction::ToggleCloseOnExit => {
                state.config.close_launcher_on_exit = !state.config.close_launcher_on_exit;
                state.save_config();
            }
            OutpostAction::ToggleReducedMotion => {
                state.reduced_motion = !state.reduced_motion;
                state.ui_dirty = true;
            }
            OutpostAction::ApplyJvmArgs => {
                let parsed: Vec<String> = state
                    .settings_jvm_args
                    .split_whitespace()
                    .map(|s| s.to_owned())
                    .collect();
                match validate_user_jvm_args(&parsed) {
                    Ok(()) => {
                        state.config.active_installation_mut().jvm_args = parsed;
                        state.save_config();
                        state.push_toast("Validated & saved JVM arguments.", ToastKind::Success);
                    }
                    Err(e) => {
                        state.push_toast(format!("Invalid JVM arg: {e}"), ToastKind::Error);
                    }
                }
            }
            OutpostAction::ApplyGameDir => {
                let trimmed = state.settings_game_dir.trim().to_owned();
                state.config.active_installation_mut().game_dir = if trimmed.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(trimmed))
                };
                state.refresh_local_versions();
                state.save_config();
                state.push_toast("Saved custom game directory.", ToastKind::Success);
            }
            OutpostAction::ResetGameDir => {
                state.settings_game_dir.clear();
                state.config.active_installation_mut().game_dir = None;
                state.save_config();
                state.push_toast("Reset game directory to default.", ToastKind::Info);
            }
            OutpostAction::OpenMinecraftDir => {
                let dir = state.active_game_dir();
                let _ = open_directory_in_explorer(&dir);
            }
            OutpostAction::OpenOutpostDir => {
                let dir = state.config_dir.clone();
                let _ = open_directory_in_explorer(&dir);
            }
            OutpostAction::RefreshLogs => {
                state.log_refresh_nonce += 1;
                state.ui_dirty = true;
            }
            OutpostAction::ScanInstallationHealth => {
                let inst = state.config.active_installation().clone();
                let installed = state.is_version_installed_locally(&inst.version_id);
                let req_java = state.required_java_for_version(&inst.version_id);
                let has_java = state.has_compatible_java_for(&inst.version_id);
                let signed_in = state.accounts.active().is_some();
                let summary = format!(
                    "Version {}: {} | Required Java {}: {} | Account: {}",
                    inst.version_id,
                    if installed {
                        "Installed locally"
                    } else {
                        "Not yet downloaded"
                    },
                    req_java,
                    if has_java {
                        "Compatible runtime ready"
                    } else {
                        "Missing compatible Java"
                    },
                    if signed_in {
                        "Signed in"
                    } else {
                        "Not signed in"
                    },
                );
                state.install_scan_summary = Some(summary);
                state.push_toast("Installation health scan complete.", ToastKind::Info);
                state.ui_dirty = true;
            }
            OutpostAction::AnalyzeLatestCrash => {
                let game_dir = state.active_game_dir();
                let launcher_log = state
                    .diagnostics
                    .as_ref()
                    .and_then(|d| std::fs::read_to_string(d.launcher_log_path()).ok())
                    .unwrap_or_default();
                let mc_context = read_latest_minecraft_crash_context(&game_dir);
                let combined = match mc_context {
                    Some(ref ctx) => format!("{launcher_log}\n{ctx}"),
                    None => launcher_log,
                };
                let diagnosis = analyze_crash_log(&combined);
                state.last_diagnosis = Some(diagnosis);
                state.crash_context_excerpt = mc_context;
                state.push_toast("Analyzed latest available logs.", ToastKind::Info);
                state.ui_dirty = true;
            }
            OutpostAction::ClearDiagnosticHistory => {
                let logs_dir = state
                    .config_dir
                    .parent()
                    .unwrap_or(&state.config_dir)
                    .join("logs");
                let count = clear_safe_diagnostic_history(&logs_dir).unwrap_or(0);
                state.last_diagnosis = None;
                state.crash_context_excerpt = None;
                state.push_toast(
                    format!("Cleared {count} archived diagnostic log file(s)."),
                    ToastKind::Info,
                );
                state.ui_dirty = true;
            }
            OutpostAction::CopyDiagnostics => {
                let report = state.build_diagnostic_report();
                if copy_to_clipboard(&report) {
                    state.push_toast("Copied diagnostic report to clipboard.", ToastKind::Success);
                } else {
                    state.push_toast("Clipboard copy unavailable.", ToastKind::Warning);
                }
            }
            OutpostAction::OpenLogsDir => {
                if let Some(ref d) = state.diagnostics {
                    if let Some(parent) = d.launcher_log_path().parent() {
                        let _ = open_directory_in_explorer(&parent.to_path_buf());
                    }
                }
            }
            OutpostAction::ExportDiagnosticReport => {
                let report = state.build_diagnostic_report();
                let out_path = state.config_dir.join("outpost-diagnostic-report.txt");
                if std::fs::write(&out_path, report.as_bytes()).is_ok() {
                    state.push_toast(
                        format!("Exported to {}", out_path.display()),
                        ToastKind::Success,
                    );
                } else {
                    state.push_toast("Failed to export diagnostic report.", ToastKind::Error);
                }
            }
            OutpostAction::FocusInput(field) => {
                state.focused_input = *field;
                state.ui_dirty = true;
            }
        }
    }

    if state.hovered_tooltip != new_tooltip {
        state.hovered_tooltip = new_tooltip;
        state.ui_dirty = true;
    }
}

fn handle_keyboard_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    mut key_ev: MessageReader<KeyboardInput>,
    mut state: ResMut<OutpostLauncherState>,
    mut chrome: ResMut<WindowChromeState>,
    mut focus: ResMut<FocusManager>,
    root_q: Query<Entity, With<UiRootContainer>>,
    children_q: Query<&Children>,
    node_q: Query<(
        &Focusable,
        &OutpostAction,
        Option<&Node>,
        Option<&Visibility>,
    )>,
    hidden_q: Query<(Option<&Node>, Option<&Visibility>)>,
) {
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let ctrl_held = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let roots: Vec<Entity> = root_q.iter().collect();

    for ev in key_ev.read() {
        if ev.state != ButtonState::Pressed {
            continue;
        }
        let active_scope =
            FocusManager::active_scope(state.confirm_dialog.is_some(), state.create_modal.open);

        if ev.logical_key == Key::Escape {
            if ev.repeat {
                continue;
            }
            if state.confirm_dialog.is_some() {
                state.confirm_dialog = None;
                state.ui_dirty = true;
            } else if state.create_modal.open {
                state.create_modal.open = false;
                state.focused_input = FocusedInput::None;
                state.ui_dirty = true;
            } else if state.focused_input != FocusedInput::None {
                state.focused_input = FocusedInput::None;
                state.ui_dirty = true;
            } else if focus.current.is_some() {
                focus.clear();
            }
            continue;
        }

        // When ConfirmDialog is open or when NOT typing inside a text input,
        // Tab/Shift+Tab/Arrows traverse all enabled focusable controls in DOM/visual order
        // within the active scope (Main or modal). Background text inputs cannot receive
        // keystrokes while ConfirmDialog is open.
        if active_scope == FocusScope::ConfirmDialog || state.focused_input == FocusedInput::None {
            let entries =
                collect_focus_entries(&roots, active_scope, &children_q, &node_q, &hidden_q);
            match ev.logical_key {
                Key::Tab => {
                    focus.step(&entries, active_scope, !shift_held);
                }
                Key::ArrowDown | Key::ArrowRight => {
                    focus.step(&entries, active_scope, true);
                }
                Key::ArrowUp | Key::ArrowLeft => {
                    focus.step(&entries, active_scope, false);
                }
                Key::Enter | Key::Space => {
                    if ev.repeat {
                        continue;
                    }
                    let is_space = ev.logical_key == Key::Space;
                    if let Some(idx) = focus.resolve_index(&entries, active_scope) {
                        let entry = &entries[idx];
                        if FocusManager::should_activate(entry.kind, is_space, false) {
                            chrome.pending_kb_target = Some(entry.target.clone());
                        }
                    }
                }
                Key::PageDown if active_scope == FocusScope::Main => {
                    chrome.scroll_y += 320.0;
                }
                Key::PageUp if active_scope == FocusScope::Main => {
                    chrome.scroll_y = (chrome.scroll_y - 320.0).max(0.0);
                }
                Key::Home if active_scope == FocusScope::Main => {
                    chrome.scroll_y = 0.0;
                }
                Key::End if active_scope == FocusScope::Main => {
                    chrome.scroll_y = 100_000.0;
                }
                _ => {}
            }
            continue;
        }

        // Tab/Shift+Tab while editing a text input blurs the input and moves focus to the
        // next/previous control in the active scope.
        if ev.logical_key == Key::Tab {
            state.focused_input = FocusedInput::None;
            let entries =
                collect_focus_entries(&roots, active_scope, &children_q, &node_q, &hidden_q);
            focus.step(&entries, active_scope, !shift_held);
            state.ui_dirty = true;
            continue;
        }

        if ev.logical_key == Key::Enter {
            match state.focused_input {
                FocusedInput::ModalInstallName => {
                    let name = state.create_modal.name.trim().to_owned();
                    if name.is_empty() {
                        state.push_toast("Installation name cannot be empty.", ToastKind::Warning);
                    } else {
                        let mut inst = OutpostInstallationConfig::default_installation(
                            state.create_modal.version_id.clone(),
                        );
                        inst.name = name;
                        state.config.active_installation_id = inst.id;
                        state.config.installations.push(inst);
                        state.create_modal.open = false;
                        state.focused_input = FocusedInput::None;
                        state.sync_installation_inputs();
                        state.save_config();
                        state.push_toast("Created new installation.", ToastKind::Success);
                    }
                }
                FocusedInput::SettingsJvmArgs => {
                    let parsed: Vec<String> = state
                        .settings_jvm_args
                        .split_whitespace()
                        .map(|s| s.to_owned())
                        .collect();
                    match validate_user_jvm_args(&parsed) {
                        Ok(()) => {
                            state.config.active_installation_mut().jvm_args = parsed;
                            state.save_config();
                            state.focused_input = FocusedInput::None;
                            state
                                .push_toast("Validated & saved JVM arguments.", ToastKind::Success);
                        }
                        Err(e) => {
                            state.push_toast(format!("Invalid JVM arg: {e}"), ToastKind::Error);
                        }
                    }
                }
                FocusedInput::SettingsGameDir => {
                    let trimmed = state.settings_game_dir.trim().to_owned();
                    state.config.active_installation_mut().game_dir = if trimmed.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(trimmed))
                    };
                    state.refresh_local_versions();
                    state.save_config();
                    state.focused_input = FocusedInput::None;
                    state.push_toast("Saved custom game directory.", ToastKind::Success);
                }
                FocusedInput::VersionSearch => {
                    state.focused_input = FocusedInput::None;
                    state.active_tab = LauncherTab::Installations;
                    chrome.scroll_y = 0.0;
                    state.ui_dirty = true;
                }
                _ => {
                    state.focused_input = FocusedInput::None;
                    state.ui_dirty = true;
                }
            }
            continue;
        }

        let target = match state.focused_input {
            FocusedInput::None => continue,
            FocusedInput::ModalInstallName => &mut state.create_modal.name,
            FocusedInput::VersionSearch => &mut state.version_search,
            FocusedInput::SettingsJvmArgs => &mut state.settings_jvm_args,
            FocusedInput::SettingsGameDir => &mut state.settings_game_dir,
            FocusedInput::AccountsClientId => &mut state.accounts_client_id_input,
            FocusedInput::OfflineUsername => &mut state.offline_username_input,
        };

        // Handle Ctrl shortcuts inside text inputs without leaking literal key characters.
        if ctrl_held {
            if let Key::Character(txt) = &ev.logical_key {
                if txt.eq_ignore_ascii_case("v") && !ev.repeat {
                    if let Some(pasted) = read_from_clipboard() {
                        let clean = sanitize_paste_text(&pasted, target.len(), 200);
                        if !clean.is_empty() {
                            target.push_str(&clean);
                            state.ui_dirty = true;
                        }
                    }
                }
            }
            continue;
        }

        match &ev.logical_key {
            Key::Backspace => {
                target.pop();
                state.ui_dirty = true;
            }
            Key::Space => {
                if target.len() < 200 {
                    target.push(' ');
                    state.ui_dirty = true;
                }
            }
            Key::Character(txt) => {
                for ch in txt.chars() {
                    if !ch.is_control() && target.len() < 200 {
                        target.push(ch);
                    }
                }
                state.ui_dirty = true;
            }
            _ => {}
        }
    }
}

fn animate_spinners_and_toasts(
    time: Res<Time>,
    active_theme: Res<ActiveTheme>,
    mut state: ResMut<OutpostLauncherState>,
    mut dots: Query<(&AnimatedSpinnerDot, &mut BackgroundColor)>,
) {
    let animating =
        state.launch_phase.is_busy() || state.java_download_in_progress || state.auth_in_progress;
    if animating && !state.reduced_motion {
        let t = time.elapsed_secs();
        for (dot, mut bg) in &mut dots {
            let alpha = 0.35 + 0.65 * ((t * 5.0 + dot.phase_offset).sin() * 0.5 + 0.5);
            let target_bg = active_theme.palette.accent_primary.with_alpha(alpha);
            if bg.0 != target_bg {
                bg.0 = target_bg;
            }
        }
    }

    if !state.toasts.is_empty() {
        let now = Instant::now();
        let before = state.toasts.len();
        state
            .toasts
            .retain(|t| now.duration_since(t.created_at) < Duration::from_secs(4));
        if state.toasts.len() != before {
            state.ui_dirty = true;
        }
    }
}

fn rebuild_ui_when_dirty(
    mut commands: Commands,
    mut state: ResMut<OutpostLauncherState>,
    mut active_theme: ResMut<ActiveTheme>,
    mut clear_color: ResMut<ClearColor>,
    chrome: Res<WindowChromeState>,
    fonts: Res<OutpostFonts>,
    existing: Query<Entity, With<UiRootContainer>>,
) {
    if !state.ui_dirty {
        return;
    }
    state.ui_dirty = false;

    for e in &existing {
        commands.entity(e).despawn();
    }

    let preset = state.theme_preset();
    active_theme.set(preset);
    *clear_color = ClearColor(active_theme.palette.bg_main);
    theme::set_active_theme(preset);
    let palette = active_theme.palette;

    let bg_handle = match preset {
        theme::ThemePreset::Obsidian => state
            .bg_portal_hero_handle
            .as_ref()
            .or(state.bg_castle_handle.as_ref()),
        theme::ThemePreset::Midnight => state
            .bg_sunset_handle
            .as_ref()
            .or(state.bg_portal_hero_handle.as_ref()),
        _ => state
            .bg_castle_handle
            .as_ref()
            .or(state.bg_sunset_handle.as_ref()),
    };

    commands
        .spawn((
            UiRootContainer,
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                position_type: PositionType::Relative,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(palette.bg_main),
        ))
        .with_children(|shell| {
            // Full-window scenic Minecraft-inspired landscape backdrop
            if let Some(bg) = bg_handle {
                shell.spawn((
                    ImageNode {
                        image: bg.clone(),
                        color: palette.bg_tint_image,
                        image_mode: NodeImageMode::Stretch,
                        ..default()
                    },
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                ));
            }
            // Atmospheric translucent scrim for contrast & layered glass depth
            shell.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(palette.bg_scrim),
            ));

            // Custom Glassmorphic Top Bar
            shell
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(metrics::TITLEBAR_HEIGHT),
                        padding: UiRect::horizontal(Val::Px(12.0)),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(12.0),
                        border: UiRect::bottom(Val::Px(1.0)),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    BackgroundColor(palette.bg_titlebar),
                    BorderColor::all(palette.border_subtle),
                ))
                .with_children(|tb| {
                    // Drag region + app icon & title
                    tb.spawn((
                        Interaction::default(),
                        TitleBarDragRegion,
                        Node {
                            flex_grow: 1.0,
                            height: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(10.0),
                            ..default()
                        },
                    ))
                    .with_children(|left| {
                        if let Some(ref ic) = state.icon_handle {
                            left.spawn((
                                ImageNode::new(ic.clone()),
                                Node {
                                    width: Val::Px(20.0),
                                    height: Val::Px(20.0),
                                    border_radius: metrics::radius(4.0),
                                    ..default()
                                },
                            ));
                        }
                        let page_title = match state.active_tab {
                            LauncherTab::Play => "Home",
                            LauncherTab::Accounts => "Accounts",
                            LauncherTab::Installations => "Installations",
                            LauncherTab::Settings => "Settings",
                            LauncherTab::Logs => "Logs & Diagnostics",
                            LauncherTab::About => "About",
                            LauncherTab::Changelog => "Changelog",
                        };
                        left.spawn((
                            Text::new(format!("OUTPOST  ·  {page_title}")),
                            fonts.label(),
                            TextColor(palette.text_main),
                        ));
                        left.spawn((
                            Text::new(format!("v{OUTPOST_VERSION}")),
                            fonts.caption(),
                            TextColor(palette.text_muted),
                        ));
                    });

                    // Real Version Catalogue Search Field
                    let search_focused = state.focused_input == FocusedInput::VersionSearch;
                    let search_display = if state.version_search.is_empty() {
                        if search_focused {
                            "|".to_owned()
                        } else {
                            "Search Minecraft versions...".to_owned()
                        }
                    } else if search_focused {
                        format!("{}|", state.version_search)
                    } else {
                        state.version_search.clone()
                    };
                    tb.spawn((
                        Interaction::default(),
                        Focusable::text_input(FocusScope::Main),
                        OutpostAction::FocusInput(FocusedInput::VersionSearch),
                        Node {
                            width: Val::Px(240.0),
                            height: Val::Px(28.0),
                            padding: UiRect::horizontal(Val::Px(10.0)),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(7.0),
                            border: UiRect::all(Val::Px(if search_focused { 1.5 } else { 1.0 })),
                            border_radius: metrics::radius(metrics::RADIUS_PILL),
                            flex_shrink: 1.0,
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BackgroundColor(palette.surface_input),
                        BorderColor::all(if search_focused {
                            palette.accent_primary
                        } else {
                            palette.border_subtle
                        }),
                    ))
                    .with_children(|sb| {
                        spawn_icon(sb, IconKind::Search, palette.text_muted, 12.0);
                        sb.spawn((
                            Text::new(search_display),
                            fonts.caption(),
                            TextColor(if state.version_search.is_empty() && !search_focused {
                                palette.text_muted
                            } else {
                                palette.text_main
                            }),
                        ));
                    });

                    // Quick Theme Cycle Pill
                    let next_theme = active_theme.preset.next();
                    tb.spawn((
                        Interaction::default(),
                        Focusable::button(false),
                        StyledButton {
                            variant: ButtonVariant::Ghost,
                            disabled: false,
                        },
                        OutpostAction::SetThemePreset(next_theme.id().to_owned()),
                        Node {
                            height: Val::Px(28.0),
                            padding: UiRect::horizontal(Val::Px(10.0)),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(6.0),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: metrics::radius(metrics::RADIUS_PILL),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        BackgroundColor(palette.surface_primary),
                        BorderColor::all(palette.border_subtle),
                    ))
                    .with_children(|tp| {
                        tp.spawn((
                            Node {
                                width: Val::Px(8.0),
                                height: Val::Px(8.0),
                                border_radius: metrics::radius(99.0),
                                ..default()
                            },
                            BackgroundColor(palette.accent_primary),
                        ));
                        tp.spawn((
                            Text::new(active_theme.preset.label()),
                            fonts.caption(),
                            TextColor(palette.text_main),
                        ));
                    });

                    // Window control buttons
                    tb.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(4.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|ctrls| {
                        let max_icon = if chrome.maximized {
                            IconKind::Restore
                        } else {
                            IconKind::Maximize
                        };
                        for (action, icon) in [
                            (OutpostAction::WindowMinimize, IconKind::Minimize),
                            (OutpostAction::WindowMaximizeToggle, max_icon),
                            (OutpostAction::WindowClose, IconKind::Close),
                        ] {
                            let is_close = action == OutpostAction::WindowClose;
                            ctrls
                                .spawn((
                                    Interaction::default(),
                                    Focusable::button(false),
                                    StyledButton {
                                        variant: if is_close {
                                            ButtonVariant::Danger
                                        } else {
                                            ButtonVariant::Ghost
                                        },
                                        disabled: false,
                                    },
                                    action,
                                    Node {
                                        width: Val::Px(38.0),
                                        height: Val::Px(30.0),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        border_radius: metrics::radius(metrics::RADIUS_SM),
                                        ..default()
                                    },
                                    BackgroundColor(Color::NONE),
                                ))
                                .with_children(|b| {
                                    spawn_icon(
                                        b,
                                        icon,
                                        if is_close {
                                            palette.error
                                        } else {
                                            palette.text_secondary
                                        },
                                        12.0,
                                    );
                                });
                        }
                    });
                });

            // Body: Sidebar + Scrollable Main Content
            shell
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Row,
                    ..default()
                })
                .with_children(|body| {
                    // Navigation Sidebar
                    let side_w = if state.sidebar_collapsed {
                        metrics::SIDEBAR_COLLAPSED_WIDTH
                    } else {
                        metrics::SIDEBAR_WIDTH
                    };

                    body.spawn((
                        Node {
                            width: Val::Px(side_w),
                            height: Val::Percent(100.0),
                            padding: UiRect::all(Val::Px(14.0)),
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::SpaceBetween,
                            border: UiRect::right(Val::Px(1.0)),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        BackgroundColor(palette.bg_sidebar),
                        BorderColor::all(palette.border_subtle),
                    ))
                    .with_children(|side| {
                        side.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(6.0),
                            ..default()
                        })
                        .with_children(|top| {
                            // Brand header + collapse toggle
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                margin: UiRect::bottom(Val::Px(10.0)),
                                ..default()
                            })
                            .with_children(|brand| {
                                if !state.sidebar_collapsed {
                                    brand
                                        .spawn(Node {
                                            flex_direction: FlexDirection::Row,
                                            align_items: AlignItems::Center,
                                            column_gap: Val::Px(10.0),
                                            ..default()
                                        })
                                        .with_children(|b| {
                                            if let Some(ref logo) = state.logo_handle {
                                                b.spawn((
                                                    ImageNode::new(logo.clone()),
                                                    Node {
                                                        width: Val::Px(36.0),
                                                        height: Val::Px(36.0),
                                                        border_radius: metrics::radius(8.0),
                                                        ..default()
                                                    },
                                                ));
                                            }
                                            b.spawn(Node {
                                                flex_direction: FlexDirection::Column,
                                                ..default()
                                            })
                                            .with_children(|txt| {
                                                txt.spawn((
                                                    Text::new("OUTPOST"),
                                                    fonts.heading_md(),
                                                    TextColor(palette.text_main),
                                                ));
                                                txt.spawn((
                                                    Text::new("PLAY BEYOND LIMITS"),
                                                    fonts.caption(),
                                                    TextColor(palette.accent_hover),
                                                ));
                                            });
                                        });
                                }

                                brand
                                    .spawn((
                                        Interaction::default(),
                                        Focusable::button(false),
                                        StyledButton {
                                            variant: ButtonVariant::Ghost,
                                            disabled: false,
                                        },
                                        OutpostAction::ToggleSidebar,
                                        Node {
                                            width: Val::Px(32.0),
                                            height: Val::Px(32.0),
                                            justify_content: JustifyContent::Center,
                                            align_items: AlignItems::Center,
                                            border_radius: metrics::radius(metrics::RADIUS_SM),
                                            ..default()
                                        },
                                        BackgroundColor(Color::NONE),
                                    ))
                                    .with_children(|b| {
                                        spawn_icon(b, IconKind::Menu, palette.text_secondary, 15.0);
                                    });
                            });

                            // Navigation Items
                            for (tab, icon, label) in [
                                (LauncherTab::Play, IconKind::Play, "Home"),
                                (LauncherTab::Installations, IconKind::Layers, "Installations"),
                                (LauncherTab::Accounts, IconKind::User, "Accounts"),
                                (LauncherTab::Settings, IconKind::Sliders, "Settings"),
                                (LauncherTab::Logs, IconKind::Terminal, "Logs"),
                                (LauncherTab::About, IconKind::Info, "About"),
                                (LauncherTab::Changelog, IconKind::Copy, "Changelog"),
                            ] {
                                let active = state.active_tab == tab;
                                top.spawn((
                                    Interaction::default(),
                                    Focusable::button(false),
                                    StyledButton {
                                        variant: ButtonVariant::Ghost,
                                        disabled: false,
                                    },
                                    OutpostAction::SwitchTab(tab),
                                    Node {
                                        width: Val::Percent(100.0),
                                        height: Val::Px(40.0),
                                        padding: UiRect::horizontal(Val::Px(10.0)),
                                        flex_direction: FlexDirection::Row,
                                        align_items: AlignItems::Center,
                                        column_gap: Val::Px(12.0),
                                        border: UiRect::all(Val::Px(if active { 1.0 } else { 0.0 })),
                                        border_radius: metrics::radius(metrics::RADIUS_SM),
                                        ..default()
                                    },
                                    BackgroundColor(if active {
                                        palette.accent_subtle_bg
                                    } else {
                                        Color::NONE
                                    }),
                                    BorderColor::all(if active {
                                        palette.accent_primary.with_alpha(0.45)
                                    } else {
                                        Color::NONE
                                    }),
                                ))
                                .with_children(|item| {
                                    // Active pill bar
                                    item.spawn((
                                        Node {
                                            width: Val::Px(3.0),
                                            height: Val::Px(18.0),
                                            border_radius: metrics::radius(99.0),
                                            ..default()
                                        },
                                        BackgroundColor(if active {
                                            palette.accent_primary
                                        } else {
                                            Color::NONE
                                        }),
                                    ));
                                    spawn_icon(
                                        item,
                                        icon,
                                        if active {
                                            palette.accent_primary
                                        } else {
                                            palette.text_secondary
                                        },
                                        15.0,
                                    );
                                    if !state.sidebar_collapsed {
                                        item.spawn((
                                            Text::new(label),
                                            fonts.label(),
                                            TextColor(if active {
                                                palette.text_main
                                            } else {
                                                palette.text_secondary
                                            }),
                                        ));
                                    }
                                });
                            }
                        });

                        // Sidebar Footer: Compact Theme Switcher + Active Account Pill
                        if !state.sidebar_collapsed {
                            let cur_theme = active_theme.preset;
                            let next_theme = cur_theme.next();
                            let acc_label = state
                                .accounts
                                .active()
                                .map(|a| a.username.as_str())
                                .unwrap_or("Not signed in");
                            side.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|footer_col| {
                                footer_col
                                    .spawn((
                                        Interaction::default(),
                                        Focusable::button(false),
                                        StyledButton {
                                            variant: ButtonVariant::Secondary,
                                            disabled: false,
                                        },
                                        OutpostAction::SetThemePreset(next_theme.id().to_owned()),
                                        Node {
                                            width: Val::Percent(100.0),
                                            height: Val::Px(32.0),
                                            padding: UiRect::horizontal(Val::Px(10.0)),
                                            flex_direction: FlexDirection::Row,
                                            justify_content: JustifyContent::SpaceBetween,
                                            align_items: AlignItems::Center,
                                            border: UiRect::all(Val::Px(1.0)),
                                            border_radius: metrics::radius(metrics::RADIUS_SM),
                                            ..default()
                                        },
                                        BackgroundColor(palette.surface_primary),
                                        BorderColor::all(palette.border_subtle),
                                    ))
                                    .with_children(|tbtn| {
                                        tbtn.spawn(Node {
                                            flex_direction: FlexDirection::Row,
                                            align_items: AlignItems::Center,
                                            column_gap: Val::Px(7.0),
                                            ..default()
                                        })
                                        .with_children(|l| {
                                            l.spawn((
                                                Node {
                                                    width: Val::Px(9.0),
                                                    height: Val::Px(9.0),
                                                    border_radius: metrics::radius(99.0),
                                                    ..default()
                                                },
                                                BackgroundColor(palette.accent_primary),
                                            ));
                                            l.spawn((
                                                Text::new(cur_theme.label()),
                                                fonts.caption(),
                                                TextColor(palette.text_main),
                                            ));
                                        });
                                        tbtn.spawn((
                                            Text::new("Switch"),
                                            fonts.caption(),
                                            TextColor(palette.text_muted),
                                        ));
                                    });

                                footer_col
                                    .spawn((
                                        Node {
                                            width: Val::Percent(100.0),
                                            padding: UiRect::all(Val::Px(10.0)),
                                            flex_direction: FlexDirection::Row,
                                            align_items: AlignItems::Center,
                                            column_gap: Val::Px(10.0),
                                            border: UiRect::all(Val::Px(1.0)),
                                            border_radius: metrics::radius(metrics::RADIUS_SM),
                                            ..default()
                                        },
                                        BackgroundColor(palette.surface_primary),
                                        BorderColor::all(palette.border_subtle),
                                    ))
                                    .with_children(|foot| {
                                        spawn_icon(
                                            foot,
                                            IconKind::User,
                                            if state.accounts.active().is_some() {
                                                palette.accent_primary
                                            } else {
                                                palette.text_muted
                                            },
                                            16.0,
                                        );
                                        foot.spawn(Node {
                                            flex_direction: FlexDirection::Column,
                                            ..default()
                                        })
                                        .with_children(|t| {
                                            t.spawn((
                                                Text::new(acc_label),
                                                fonts.label(),
                                                TextColor(palette.text_main),
                                            ));
                                            t.spawn((
                                                Text::new(if state.accounts.active().is_some() {
                                                    "Signed in"
                                                } else {
                                                    "Offline-First"
                                                }),
                                                fonts.caption(),
                                                TextColor(palette.text_muted),
                                            ));
                                        });
                                    });
                            });
                        }
                    });

                    // Main Scrollable Content Area + Visible Vertical Scrollbar
                    body.spawn(Node {
                        flex_grow: 1.0,
                        min_width: Val::Px(0.0),
                        min_height: Val::Px(0.0),
                        height: Val::Percent(100.0),
                        flex_direction: FlexDirection::Row,
                        ..default()
                    })
                    .with_children(|viewport| {
                        viewport
                            .spawn((
                                MainScrollContainer,
                                Node {
                                    flex_grow: 1.0,
                                    min_width: Val::Px(0.0),
                                    min_height: Val::Px(0.0),
                                    height: Val::Percent(100.0),
                                    overflow: Overflow::clip(),
                                    position_type: PositionType::Relative,
                                    ..default()
                                },
                                BackgroundColor(Color::NONE),
                            ))
                            .with_children(|clip| {
                                clip.spawn((
                                    MainScrollContent,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(0.0),
                                        right: Val::Px(0.0),
                                        top: Val::Px(-chrome.scroll_y),
                                        width: Val::Percent(100.0),
                                        padding: UiRect {
                                            left: Val::Px(18.0),
                                            right: Val::Px(14.0),
                                            top: Val::Px(12.0),
                                            bottom: Val::Px(10.0),
                                        },
                                        flex_direction: FlexDirection::Column,
                                        row_gap: Val::Px(10.0),
                                        ..default()
                                    },
                                ))
                                .with_children(|content| match state.active_tab {
                                    LauncherTab::Play => {
                                        screens::play::build_play_screen(content, &state, &fonts)
                                    }
                                    LauncherTab::Accounts => {
                                        screens::accounts::build_accounts_screen(
                                            content, &state, &fonts,
                                        )
                                    }
                                    LauncherTab::Installations => {
                                        screens::installations::build_installations_screen(
                                            content, &state, &fonts,
                                        )
                                    }
                                    LauncherTab::Settings => {
                                        screens::settings::build_settings_screen(
                                            content, &state, &fonts,
                                        )
                                    }
                                    LauncherTab::Logs => {
                                        screens::logs::build_logs_screen(content, &state, &fonts)
                                    }
                                    LauncherTab::About => {
                                        screens::about::build_about_screen(content, &state, &fonts)
                                    }
                                    LauncherTab::Changelog => {
                                        screens::about::build_changelog_screen(content, &fonts)
                                    }
                                });
                            });

                        // Visible Vertical Scrollbar Track & Draggable Thumb
                        viewport
                            .spawn((
                                Interaction::default(),
                                MainScrollbarTrack,
                                Node {
                                    width: Val::Px(16.0),
                                    height: Val::Percent(100.0),
                                    flex_shrink: 0.0,
                                    display: Display::Flex,
                                    position_type: PositionType::Relative,
                                    border: UiRect::left(Val::Px(1.0)),
                                    ..default()
                                },
                                BackgroundColor(palette.bg_sidebar.with_alpha(0.35)),
                                BorderColor::all(palette.border_subtle.with_alpha(0.45)),
                            ))
                            .with_children(|track| {
                                track.spawn((
                                    Interaction::default(),
                                    MainScrollbarThumb,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(3.0),
                                        top: Val::Px(2.0),
                                        width: Val::Px(10.0),
                                        height: Val::Px(96.0),
                                        border_radius: metrics::radius(metrics::RADIUS_PILL),
                                        ..default()
                                    },
                                    BackgroundColor(palette.text_secondary.with_alpha(0.75)),
                                ));
                            });
                    });
                });

            // Persistent Glassmorphic Bottom Status & Launch Dock
            let dock_inst = state.config.active_installation();
            let dock_installed = state.is_version_installed_locally(&dock_inst.version_id);
            let dock_status_color = match &state.launch_phase {
                LaunchPhase::LaunchFailed(_) => palette.error,
                LaunchPhase::GameRunning { .. } | LaunchPhase::ReadyToPlay if dock_installed => {
                    palette.success
                }
                LaunchPhase::Downloading { .. }
                | LaunchPhase::VerifyingFiles
                | LaunchPhase::CheckingInstallation
                | LaunchPhase::PreparingLaunch
                | LaunchPhase::Launching => palette.info,
                _ => palette.warning,
            };
            shell
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(46.0),
                        padding: UiRect::horizontal(Val::Px(16.0)),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(12.0),
                        border: UiRect::top(Val::Px(1.0)),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    BackgroundColor(palette.bg_bottombar),
                    BorderColor::all(palette.border_subtle),
                ))
                .with_children(|dock| {
                    dock.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(10.0),
                        flex_shrink: 1.0,
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|left| {
                        left.spawn((
                            Node {
                                width: Val::Px(8.0),
                                height: Val::Px(8.0),
                                border_radius: metrics::radius(99.0),
                                flex_shrink: 0.0,
                                ..default()
                            },
                            BackgroundColor(dock_status_color),
                        ));
                        left.spawn((
                            Text::new(format!(
                                "{}  ·  {}",
                                state.config.launch_mode.label(),
                                state.status_banner
                            )),
                            fonts.caption(),
                            TextColor(palette.text_secondary),
                        ));
                    });

                    dock.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|right| {
                        spawn_button(
                            right,
                            &fonts,
                            OutpostAction::SwitchTab(LauncherTab::Logs),
                            "Logs",
                            ButtonVariant::Ghost,
                            Some(IconKind::Terminal),
                            None,
                            false,
                            Some("Open Logs & Diagnostics"),
                        );
                        let dock_readiness = state.launch_readiness();
                        let dock_play_disabled = state.launch_phase.is_busy()
                            || state.process.state() == GameProcessState::Running
                            || !dock_readiness.is_ready();
                        spawn_button(
                            right,
                            &fonts,
                            OutpostAction::PlayOrInstall,
                            if state.launch_phase.is_busy() {
                                "Working..."
                            } else {
                                "Play"
                            },
                            ButtonVariant::Primary,
                            Some(IconKind::Play),
                            None,
                            dock_play_disabled,
                            Some(if !dock_readiness.is_ready() {
                                "Game launch requires a verified identity (Online mode coming later)"
                            } else {
                                "Launch active Minecraft installation"
                            }),
                        );
                    });
                });

            // Modal: Create New Installation
            if state.create_modal.open {
                shell
                    .spawn((
                        Interaction::default(),
                        GlobalZIndex(100),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            padding: UiRect::all(Val::Px(16.0)),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(palette.surface_overlay),
                    ))
                    .with_children(|overlay| {
                        overlay
                            .spawn(Node {
                                width: Val::Percent(92.0),
                                max_width: Val::Px(460.0),
                                max_height: Val::Percent(88.0),
                                overflow: Overflow::clip_y(),
                                ..default()
                            })
                            .with_children(|box_wrap| {
                                spawn_card(box_wrap, true, 18.0, |m| {
                                    m.spawn((
                                        Text::new("Create New Installation"),
                                        fonts.heading_lg(),
                                        TextColor(palette.text_main),
                                    ));
                                    spawn_input_field(
                                        m,
                                        &fonts,
                                        FocusedInput::ModalInstallName,
                                        "Installation Name",
                                        &state.create_modal.name,
                                        "My Survival Profile",
                                        state.focused_input == FocusedInput::ModalInstallName,
                                    );
                                    m.spawn(Node {
                                        width: Val::Percent(100.0),
                                        flex_direction: FlexDirection::Row,
                                        justify_content: JustifyContent::SpaceBetween,
                                        align_items: AlignItems::Center,
                                        flex_wrap: FlexWrap::Wrap,
                                        row_gap: Val::Px(8.0),
                                        ..default()
                                    })
                                    .with_children(|vrow| {
                                        vrow.spawn((
                                            Text::new(format!(
                                                "Minecraft Version: {}",
                                                state.create_modal.version_id
                                            )),
                                            fonts.label(),
                                            TextColor(palette.text_main),
                                        ));
                                        spawn_button_in(
                                            vrow,
                                            &fonts,
                                            OutpostAction::ModalCycleVersion,
                                            "Version",
                                            ButtonVariant::Secondary,
                                            None,
                                            None,
                                            false,
                                            None,
                                            FocusScope::CreateModal,
                                        );
                                    });
                                    m.spawn(Node {
                                        width: Val::Percent(100.0),
                                        flex_direction: FlexDirection::Row,
                                        justify_content: JustifyContent::FlexEnd,
                                        flex_wrap: FlexWrap::Wrap,
                                        column_gap: Val::Px(8.0),
                                        row_gap: Val::Px(8.0),
                                        margin: UiRect::top(Val::Px(6.0)),
                                        ..default()
                                    })
                                    .with_children(|btns| {
                                        spawn_button_in(
                                            btns,
                                            &fonts,
                                            OutpostAction::CloseCreateInstallModal,
                                            "Cancel",
                                            ButtonVariant::Secondary,
                                            None,
                                            None,
                                            false,
                                            None,
                                            FocusScope::CreateModal,
                                        );
                                        spawn_button_in(
                                            btns,
                                            &fonts,
                                            OutpostAction::ConfirmCreateInstall,
                                            "Create",
                                            ButtonVariant::Primary,
                                            Some(IconKind::Plus),
                                            None,
                                            false,
                                            None,
                                            FocusScope::CreateModal,
                                        );
                                    });
                                });
                            });
                    });
            }

            // Modal: Confirmation Dialog
            if let Some(ref dialog) = state.confirm_dialog {
                let (title, body_txt, confirm_lbl) = match dialog {
                    ConfirmDialogKind::DeleteInstallation { name, .. } => (
                        "Delete Installation?",
                        format!(
                            "Remove profile '{name}' from OUTPOST Launcher? Your .minecraft saves are not deleted."
                        ),
                        "Delete Profile",
                    ),
                    ConfirmDialogKind::RemoveAccount { username, .. } => (
                        "Remove Microsoft Account?",
                        format!(
                            "Sign out '{username}' and remove stored tokens from Windows Credential Manager?"
                        ),
                        "Remove Account",
                    ),
                    ConfirmDialogKind::DeleteOfflineProfile { username, .. } => (
                        "Delete Offline Profile?",
                        format!(
                            "Remove local Offline Profile '{username}'? Your worlds and Microsoft accounts will not be affected."
                        ),
                        "Delete Profile",
                    ),
                    ConfirmDialogKind::RemoveManagedJava { major, .. } => (
                        "Remove Managed Java Runtime?",
                        format!(
                            "Remove OUTPOST-managed Java {major} runtime? System-installed Java runtimes are never touched."
                        ),
                        "Remove Runtime",
                    ),
                    ConfirmDialogKind::ResetSettings => (
                        "Reset Settings to Defaults?",
                        "Reset theme, window mode, diagnostic, and download settings to defaults? Your accounts and installations will be preserved.".to_owned(),
                        "Reset Settings",
                    ),
                };

                shell
                    .spawn((
                        Interaction::default(),
                        GlobalZIndex(100),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            padding: UiRect::all(Val::Px(16.0)),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(palette.surface_overlay),
                    ))
                    .with_children(|overlay| {
                        overlay
                            .spawn(Node {
                                width: Val::Percent(92.0),
                                max_width: Val::Px(440.0),
                                max_height: Val::Percent(88.0),
                                overflow: Overflow::clip_y(),
                                ..default()
                            })
                            .with_children(|wrap| {
                                spawn_card(wrap, true, 18.0, |m| {
                                    m.spawn((
                                        Text::new(title),
                                        fonts.heading_lg(),
                                        TextColor(palette.error),
                                    ));
                                    m.spawn((
                                        Text::new(body_txt),
                                        fonts.body(),
                                        TextColor(palette.text_secondary),
                                    ));
                                    m.spawn(Node {
                                        width: Val::Percent(100.0),
                                        flex_direction: FlexDirection::Row,
                                        justify_content: JustifyContent::FlexEnd,
                                        flex_wrap: FlexWrap::Wrap,
                                        column_gap: Val::Px(8.0),
                                        row_gap: Val::Px(8.0),
                                        margin: UiRect::top(Val::Px(6.0)),
                                        ..default()
                                    })
                                    .with_children(|btns| {
                                        spawn_button_in(
                                            btns,
                                            &fonts,
                                            OutpostAction::ConfirmDialogCancel,
                                            "Cancel",
                                            ButtonVariant::Secondary,
                                            None,
                                            None,
                                            false,
                                            None,
                                            FocusScope::ConfirmDialog,
                                        );
                                        spawn_button_in(
                                            btns,
                                            &fonts,
                                            OutpostAction::ConfirmDialogAccept,
                                            confirm_lbl,
                                            ButtonVariant::Danger,
                                            Some(IconKind::Trash),
                                            None,
                                            false,
                                            None,
                                            FocusScope::ConfirmDialog,
                                        );
                                    });
                                });
                            });
                    });
            }

            // Hover Tooltip (bottom-left, tracks active sidebar width)
            if let Some(ref tip) = state.hovered_tooltip {
                let tooltip_left = if state.sidebar_collapsed {
                    metrics::SIDEBAR_COLLAPSED_WIDTH + 16.0
                } else {
                    metrics::SIDEBAR_WIDTH + 16.0
                };
                shell
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(tooltip_left),
                            bottom: Val::Px(16.0),
                            padding: UiRect::axes(Val::Px(12.0), Val::Px(7.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: metrics::radius(metrics::RADIUS_SM),
                            ..default()
                        },
                        BackgroundColor(palette.bg_titlebar),
                        BorderColor::all(palette.border_strong),
                    ))
                    .with_children(|t| {
                        t.spawn((Text::new(tip), fonts.caption(), TextColor(palette.text_main)));
                    });
            }

            // Toast Notification Stack (bottom-right)
            if !state.toasts.is_empty() {
                shell
                    .spawn(Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(20.0),
                        bottom: Val::Px(20.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(8.0),
                        align_items: AlignItems::FlexEnd,
                        ..default()
                    })
                    .with_children(|stack| {
                        for t in &state.toasts {
                            let border = match t.kind {
                                ToastKind::Success => palette.success,
                                ToastKind::Warning => palette.warning,
                                ToastKind::Error => palette.error,
                                ToastKind::Info => palette.info,
                            };
                            stack
                                .spawn((
                                    Node {
                                        padding: UiRect::axes(Val::Px(14.0), Val::Px(10.0)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: metrics::radius(metrics::RADIUS_SM),
                                        ..default()
                                    },
                                    BackgroundColor(palette.surface_elevated),
                                    BorderColor::all(border),
                                ))
                                .with_children(|toast| {
                                    toast.spawn((
                                        Text::new(&t.message),
                                        fonts.body_sm(),
                                        TextColor(palette.text_main),
                                    ));
                                });
                        }
                    });
            }
        });
}

fn sync_focus_visuals_and_scroll(
    mut commands: Commands,
    mut state: ResMut<OutpostLauncherState>,
    active_theme: Res<ActiveTheme>,
    mut chrome: ResMut<WindowChromeState>,
    mut focus: ResMut<FocusManager>,
    root_q: Query<Entity, With<UiRootContainer>>,
    children_q: Query<&Children>,
    focus_node_q: Query<(
        &Focusable,
        &OutpostAction,
        Option<&Node>,
        Option<&Visibility>,
    )>,
    hidden_q: Query<(Option<&Node>, Option<&Visibility>)>,
    styled_q: Query<&StyledButton>,
    outline_q: Query<(Entity, &Outline)>,
    container_q: Query<(&GlobalTransform, &ComputedNode), With<MainScrollContainer>>,
    elem_q: Query<(&GlobalTransform, &ComputedNode), Without<MainScrollContainer>>,
    parent_q: Query<&ChildOf>,
) {
    let active_scope =
        FocusManager::active_scope(state.confirm_dialog.is_some(), state.create_modal.open);
    let roots: Vec<Entity> = root_q.iter().collect();
    let entries =
        collect_focus_entries(&roots, active_scope, &children_q, &focus_node_q, &hidden_q);

    // Handle dialog open/close transitions uniformly for both keyboard and mouse.
    if active_scope != focus.last_scope {
        match (focus.last_scope, active_scope) {
            (FocusScope::Main, FocusScope::ConfirmDialog) => {
                // Ensure no hidden background text input captures keystrokes while ConfirmDialog is open.
                state.focused_input = FocusedInput::None;
                focus.enter_dialog(
                    FocusScope::ConfirmDialog,
                    Some(OutpostAction::ConfirmDialogCancel),
                );
            }
            (FocusScope::Main, FocusScope::CreateModal) => {
                focus.enter_dialog(
                    FocusScope::CreateModal,
                    Some(OutpostAction::FocusInput(FocusedInput::ModalInstallName)),
                );
            }
            (_, FocusScope::Main) => {
                focus.exit_dialog(&entries);
            }
            (_, other) => {
                if other == FocusScope::ConfirmDialog {
                    state.focused_input = FocusedInput::None;
                }
                let init = match other {
                    FocusScope::ConfirmDialog => Some(OutpostAction::ConfirmDialogCancel),
                    FocusScope::CreateModal => {
                        Some(OutpostAction::FocusInput(FocusedInput::ModalInstallName))
                    }
                    FocusScope::Main => None,
                };
                focus.enter_dialog(other, init);
            }
        }
    } else {
        focus.validate(&entries, active_scope);
    }

    let focused_entity = focus
        .resolve_index(&entries, active_scope)
        .map(|idx| entries[idx].entity);

    // Remove focus ring from any entity that is no longer focused.
    let mut existing_target_outline: Option<Outline> = None;
    for (e, outline) in &outline_q {
        if Some(e) != focused_entity {
            commands.entity(e).remove::<Outline>();
        } else {
            existing_target_outline = Some(*outline);
        }
    }

    // Apply non-shifting Outline focus ring only when missing or changed (avoids per-frame ECS churn).
    if let Some(target_e) = focused_entity {
        let is_danger = styled_q
            .get(target_e)
            .is_ok_and(|sb| sb.variant == ButtonVariant::Danger);
        let desired_outline = Outline {
            width: Val::Px(2.0),
            offset: Val::Px(2.0),
            color: focus_ring_color(&active_theme.palette, is_danger),
        };
        if existing_target_outline != Some(desired_outline) {
            commands.entity(target_e).insert(desired_outline);
        }

        // Keep focused controls inside the main scroll area visibly in view (logical px, DPI-safe).
        if focus.scroll_to_focused && active_scope == FocusScope::Main {
            if let Ok((c_gt, c_node)) = container_q.single() {
                let mut cur = target_e;
                let mut in_scroll = false;
                while let Ok(child_of) = parent_q.get(cur) {
                    let p = child_of.parent();
                    if container_q.get(p).is_ok() {
                        in_scroll = true;
                        break;
                    }
                    cur = p;
                }
                if in_scroll {
                    if let Ok((e_gt, e_node)) = elem_q.get(target_e) {
                        let c_inv = c_node.inverse_scale_factor();
                        let e_inv = e_node.inverse_scale_factor();
                        let c_center_y = c_gt.translation().y * c_inv;
                        let view_h = c_node.size().y * c_inv;
                        let e_center_y = e_gt.translation().y * e_inv;
                        let elem_h = e_node.size().y * e_inv;
                        if let Some(new_scroll) = compute_scroll_adjustment(
                            chrome.scroll_y,
                            c_center_y,
                            view_h,
                            e_center_y,
                            elem_h,
                            24.0,
                        ) {
                            chrome.scroll_y = new_scroll;
                        }
                        if view_h > 1.0 && elem_h > 0.5 {
                            focus.scroll_to_focused = false;
                        }
                    }
                } else {
                    focus.scroll_to_focused = false;
                }
            }
        }
    }
}

fn run_screenshot_tour(
    mut commands: Commands,
    mut tour: ResMut<ScreenshotTour>,
    mut state: ResMut<OutpostLauncherState>,
    mut chrome: ResMut<WindowChromeState>,
    mut active_theme: ResMut<ActiveTheme>,
    mut clear_color: ResMut<ClearColor>,
    mut exit_writer: MessageWriter<AppExit>,
) {
    use theme::ThemePreset;
    let Some(ref dir) = tour.dir.clone() else {
        return;
    };
    let steps: [(LauncherTab, f32, ThemePreset, &str); 14] = [
        (
            LauncherTab::Play,
            0.0,
            ThemePreset::Obsidian,
            "01_obsidian_play.png",
        ),
        (
            LauncherTab::Accounts,
            0.0,
            ThemePreset::Obsidian,
            "02_obsidian_accounts.png",
        ),
        (
            LauncherTab::Installations,
            0.0,
            ThemePreset::Obsidian,
            "03_obsidian_installations.png",
        ),
        (
            LauncherTab::Settings,
            0.0,
            ThemePreset::Obsidian,
            "04_obsidian_settings_top.png",
        ),
        (
            LauncherTab::Settings,
            950.0,
            ThemePreset::Obsidian,
            "05_obsidian_settings_themes.png",
        ),
        (
            LauncherTab::Logs,
            0.0,
            ThemePreset::Obsidian,
            "06_obsidian_logs.png",
        ),
        (
            LauncherTab::About,
            0.0,
            ThemePreset::Obsidian,
            "07_obsidian_about.png",
        ),
        (
            LauncherTab::Changelog,
            0.0,
            ThemePreset::Obsidian,
            "08_obsidian_changelog.png",
        ),
        (
            LauncherTab::Play,
            0.0,
            ThemePreset::Arctic,
            "09_arctic_light_play.png",
        ),
        (
            LauncherTab::Settings,
            950.0,
            ThemePreset::Arctic,
            "10_arctic_light_themes.png",
        ),
        (
            LauncherTab::Play,
            0.0,
            ThemePreset::Midnight,
            "11_midnight_play.png",
        ),
        (
            LauncherTab::Play,
            0.0,
            ThemePreset::Evergreen,
            "12_evergreen_play.png",
        ),
        (
            LauncherTab::Installations,
            0.0,
            ThemePreset::Obsidian,
            "13_create_modal_and_toast.png",
        ),
        (
            LauncherTab::Settings,
            950.0,
            ThemePreset::Obsidian,
            "14_collapsed_sidebar_confirm_dialog.png",
        ),
    ];
    if tour.step >= steps.len() {
        if tour.wait_frames > 10 {
            exit_writer.write(AppExit::Success);
        } else {
            tour.wait_frames += 1;
        }
        return;
    }

    let (tab, target_scroll, preset, filename) = steps[tour.step];
    if tour.wait_frames == 0 {
        state.active_tab = tab;
        state.config.theme_preset = Some(preset.id().to_owned());
        state.sidebar_collapsed = tour.step == 13;
        state.create_modal.open = tour.step == 12;
        if tour.step == 12 {
            state.create_modal.name = "Survival 26.3".into();
            state.create_modal.version_id = "26.3".into();
            state.focused_input = FocusedInput::ModalInstallName;
            state.push_toast("Theme preview toast visible", ToastKind::Success);
        } else {
            state.focused_input = FocusedInput::None;
        }
        if tour.step == 13 {
            state.confirm_dialog = Some(ConfirmDialogKind::ResetSettings);
        } else {
            state.confirm_dialog = None;
        }
        active_theme.set(preset);
        *clear_color = ClearColor(preset.palette().bg_main);
        theme::set_active_theme(preset);
        chrome.scroll_y = 0.0;
        state.ui_dirty = true;
        tour.wait_frames = 1;
        return;
    }

    tour.wait_frames += 1;
    // Apply target scroll after the rebuilt UI tree has completed layout so it is not clamped
    // against the previous screen's height.
    if tour.wait_frames == 3 {
        chrome.scroll_y = target_scroll;
    }
    if tour.wait_frames == 9 {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(filename);
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
        tour.step += 1;
        tour.wait_frames = 0;
    }
}
