//! Home screen: OUTPOST Expedition Atlas — an interactive cartographic map where
//! real local Minecraft installations appear as selectable frontier landmarks, paired
//! with an accessible List view and contextual Expedition Details panel.

use bevy::prelude::*;
use outpost_launcher_core::config::LaunchMode;
use outpost_launcher_core::java_runtime::format_display_path;
use outpost_launcher_core::process::GameProcessState;

use crate::components::{
    spawn_button, spawn_card, spawn_error_state, spawn_loading_spinner, spawn_progress_bar,
    spawn_status_pill, ButtonVariant, IconKind, SemanticTone, ThemePreviewCard,
};
use crate::state::{
    HomeViewMode, JavaRuntimeStatus, LaunchPhase, LaunchReadiness, LauncherTab, OutpostAction,
    OutpostLauncherState,
};
use crate::theme::{metrics, OutpostFonts, ThemePreset};

/// Coordinates (%) aligned to the 6 natural meadow clearings / landmarks on
/// `assets/outpost/bg_expedition_atlas.png` (western ridge, upper misty valley,
/// central crossroads, birch ridge, bridge overlook, southern forest).
const ATLAS_PINS: [(f32, f32); 6] = [
    (22.0, 44.0),
    (27.0, 20.0),
    (58.0, 38.0),
    (71.0, 22.0),
    (46.0, 68.0),
    (20.0, 74.0),
];

/// Builds the Play hero heading without repeating `version_id` when `name` already
/// contains it as a standalone token (avoiding e.g. `"Detected 26.3 — 26.3"`).
#[allow(dead_code)]
fn format_hero_title(name: &str, version_id: &str) -> String {
    let trimmed_name = name.trim();
    let trimmed_ver = version_id.trim();
    if trimmed_ver.is_empty() {
        return trimmed_name.to_owned();
    }
    let contains_exact_token = trimmed_name
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '/' | '—' | ','))
        .any(|tok| tok.eq_ignore_ascii_case(trimmed_ver));
    if contains_exact_token {
        trimmed_name.to_owned()
    } else {
        format!("{trimmed_name}  —  {trimmed_ver}")
    }
}

pub fn build_play_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    let inst = state.config.active_installation();
    let installed_locally = state.is_version_installed_locally(&inst.version_id);
    let kind_label = state.version_kind_label(&inst.version_id);
    let java_status = state.java_status_for_version(&inst.version_id);
    let readiness = state.launch_readiness();

    // 1. Compact Expedition Command Header (Atlas/List toggle + Online/Offline + Readiness)
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(10.0)),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(12.0),
                row_gap: Val::Px(8.0),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_MD),
                ..default()
            },
            BackgroundColor(p.bg_titlebar.with_alpha(0.76)),
            BorderColor::all(p.border_subtle),
        ))
        .with_children(|hdr| {
            hdr.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|left| {
                left.spawn((
                    Text::new("Expedition Atlas"),
                    fonts.heading_lg(),
                    TextColor(p.text_main),
                ));
                left.spawn((Text::new("·"), fonts.body(), TextColor(p.text_muted)));
                left.spawn((
                    Text::new(format!("{} mapped", state.config.installations.len())),
                    fonts.caption(),
                    TextColor(p.text_secondary),
                ));
            });

            hdr.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(8.0),
                row_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|right| {
                for (mode, label, icon) in [
                    (HomeViewMode::Atlas, "Atlas", IconKind::Layers),
                    (HomeViewMode::List, "List", IconKind::Menu),
                ] {
                    let selected = state.home_view_mode == mode;
                    spawn_button(
                        right,
                        fonts,
                        OutpostAction::SetHomeViewMode(mode),
                        label,
                        if selected {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        },
                        Some(icon),
                        None,
                        false,
                        None,
                    );
                }
                let online_available = state.online_mode_available();
                for mode in [LaunchMode::Online, LaunchMode::Offline] {
                    let selected = state.config.launch_mode == mode;
                    let is_disabled = mode == LaunchMode::Online && !online_available;
                    spawn_button(
                        right,
                        fonts,
                        OutpostAction::SetLaunchMode(mode),
                        if is_disabled {
                            "Online (Soon)"
                        } else {
                            mode.label()
                        },
                        if selected && !is_disabled {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        },
                        None,
                        None,
                        is_disabled,
                        Some(if is_disabled {
                            "Online mode is coming in a future release"
                        } else {
                            mode.description()
                        }),
                    );
                }
                let (phase_label, phase_tone) = match &state.launch_phase {
                    LaunchPhase::ReadyToPlay => {
                        let tone = match readiness {
                            LaunchReadiness::Ready => SemanticTone::Success,
                            LaunchReadiness::NeedsCachedAuthForOffline => SemanticTone::Info,
                            LaunchReadiness::MissingMinecraftLicense => SemanticTone::Error,
                            _ => SemanticTone::Warning,
                        };
                        (readiness.badge_label(), tone)
                    }
                    LaunchPhase::CheckingInstallation => ("Checking", SemanticTone::Info),
                    LaunchPhase::Downloading { .. } => ("Downloading", SemanticTone::Info),
                    LaunchPhase::VerifyingFiles => ("Verifying", SemanticTone::Info),
                    LaunchPhase::PreparingLaunch => ("Preparing", SemanticTone::Info),
                    LaunchPhase::Launching => ("Launching", SemanticTone::Accent),
                    LaunchPhase::GameRunning { .. } => ("Running", SemanticTone::Success),
                    LaunchPhase::LaunchFailed(_) => ("Action Needed", SemanticTone::Error),
                };
                spawn_status_pill(right, fonts, phase_label, phase_tone);
            });
        });

    // 2. Main Split Workspace: Interactive Atlas / List (left) + Expedition Details (right)
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Stretch,
            column_gap: Val::Px(14.0),
            row_gap: Val::Px(14.0),
            ..default()
        })
        .with_children(|main_row| {
            // LEFT: Interactive Expedition Atlas or Accessible List View
            if state.home_view_mode == HomeViewMode::Atlas {
                build_atlas_canvas(main_row, state, fonts);
            } else {
                build_accessible_list(main_row, state, fonts);
            }

            // RIGHT: Contextual Expedition Details Panel
            main_row
                .spawn(Node {
                    flex_grow: 1.0,
                    flex_basis: Val::Px(290.0),
                    min_width: Val::Px(260.0),
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::FlexStart,
                    row_gap: Val::Px(10.0),
                    ..default()
                })
                .with_children(|rail| {
                    // Selected Installation Details & Primary Launch Action
                    spawn_card(rail, true, 16.0, |c| {
                        c.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|h| {
                            h.spawn((
                                Text::new("Selected Landmark"),
                                fonts.caption(),
                                TextColor(p.text_muted),
                            ));
                            spawn_status_pill(
                                h,
                                fonts,
                                if installed_locally {
                                    "Installed"
                                } else {
                                    "Pending"
                                },
                                if installed_locally {
                                    SemanticTone::Success
                                } else {
                                    SemanticTone::Warning
                                },
                            );
                        });

                        c.spawn((
                            Text::new(&inst.name),
                            fonts.heading_lg(),
                            TextColor(p.text_main),
                        ));
                        c.spawn((
                            Text::new(format!(
                                "Minecraft {}  ·  {}  ·  {}–{} MB",
                                inst.version_id, kind_label, inst.min_ram_mb, inst.max_ram_mb
                            )),
                            fonts.body_sm(),
                            TextColor(p.text_secondary),
                        ));

                        let java_line = match &java_status {
                            JavaRuntimeStatus::Ready { runtime, .. } => {
                                format!("Java {} ({}) ready", runtime.major_version, runtime.vendor)
                            }
                            JavaRuntimeStatus::Missing { required_major } => {
                                format!("Java {required_major}+ missing")
                            }
                            JavaRuntimeStatus::Incompatible { required_major, .. } => {
                                format!("Needs Java {required_major}+")
                            }
                            JavaRuntimeStatus::Scanning => "Scanning Java runtimes...".into(),
                            JavaRuntimeStatus::Downloading { major_version, .. } => {
                                format!("Downloading Java {major_version}...")
                            }
                            JavaRuntimeStatus::NotChecked => "Java not checked yet".into(),
                        };
                        c.spawn((
                            Text::new(format!(
                                "{java_line}\n{}\nDir: {}",
                                readiness.mode_status_label(state.config.launch_mode),
                                format_display_path(&state.active_game_dir())
                            )),
                            fonts.caption(),
                            TextColor(p.text_muted),
                        ));

                        // Progress / Error feedback
                        if let Some(ref prog) = state.install_progress {
                            let frac = if prog.total_files > 0 {
                                prog.completed_files as f32 / prog.total_files as f32
                            } else {
                                0.15
                            };
                            let mb = prog.bytes_downloaded as f64 / (1024.0 * 1024.0);
                            spawn_progress_bar(
                                c,
                                fonts,
                                &format!(
                                    "{} ({}/{} · {:.1} MB)",
                                    prog.stage, prog.completed_files, prog.total_files, mb
                                ),
                                frac,
                                SemanticTone::Accent,
                            );
                        } else if state.launch_phase.is_busy() {
                            c.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|row| {
                                spawn_loading_spinner(row);
                                row.spawn((
                                    Text::new(&state.status_banner),
                                    fonts.caption(),
                                    TextColor(p.text_secondary),
                                ));
                            });
                        }
                        if let LaunchPhase::LaunchFailed(ref err) = state.launch_phase {
                            spawn_error_state(c, fonts, "Launch Error", err);
                        }

                        // Primary Launch or Open Accounts CTA
                        let is_running = state.process.state() == GameProcessState::Running;
                        let is_busy = state.launch_phase.is_busy();
                        let needs_accounts = !is_running
                            && !is_busy
                            && readiness.requires_accounts_screen()
                            && matches!(
                                state.launch_phase,
                                LaunchPhase::ReadyToPlay | LaunchPhase::LaunchFailed(_)
                            );
                        let play_disabled = is_busy || is_running;
                        let primary_action = if needs_accounts {
                            OutpostAction::SwitchTab(LauncherTab::Accounts)
                        } else {
                            OutpostAction::PlayOrInstall
                        };
                        let primary_label = if needs_accounts {
                            "OPEN ACCOUNTS"
                        } else {
                            state.launch_phase.button_label()
                        };
                        let primary_icon = if needs_accounts {
                            IconKind::User
                        } else {
                            IconKind::Play
                        };

                        c.spawn((
                            Interaction::default(),
                            crate::focus::Focusable::button(play_disabled),
                            primary_action,
                            crate::components::StyledButton {
                                variant: ButtonVariant::Primary,
                                disabled: play_disabled,
                            },
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Px(metrics::BTN_HEIGHT_LG),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                flex_direction: FlexDirection::Row,
                                column_gap: Val::Px(10.0),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: metrics::radius(metrics::RADIUS_MD),
                                margin: UiRect::top(Val::Px(4.0)),
                                ..default()
                            },
                            BackgroundColor(if play_disabled {
                                p.surface_elevated
                            } else {
                                p.accent_primary
                            }),
                            BorderColor::all(if play_disabled {
                                p.border_subtle
                            } else {
                                p.accent_hover
                            }),
                        ))
                        .with_children(|btn| {
                            let fg = if play_disabled {
                                p.text_muted
                            } else {
                                p.accent_text_dark
                            };
                            crate::components::spawn_icon(btn, primary_icon, fg, 16.0);
                            btn.spawn((
                                Text::new(primary_label),
                                fonts.heading_md(),
                                TextColor(fg),
                            ));
                        });

                        if state.launch_phase.can_cancel() {
                            spawn_button(
                                c,
                                fonts,
                                OutpostAction::CancelInstall,
                                "Cancel",
                                ButtonVariant::Danger,
                                Some(IconKind::Close),
                                None,
                                false,
                                None,
                            );
                        }
                        if is_running {
                            spawn_button(
                                c,
                                fonts,
                                OutpostAction::StopGame,
                                "Stop Game",
                                ButtonVariant::Danger,
                                Some(IconKind::Stop),
                                None,
                                false,
                                None,
                            );
                        }
                    });

                    // Compact Account & Quick Actions Card
                    spawn_card(rail, false, 14.0, |c| {
                        let acc = state.accounts.active();
                        c.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|h| {
                            h.spawn((
                                Text::new(
                                    acc.map(|a| a.username.as_str()).unwrap_or("Not signed in"),
                                ),
                                fonts.label(),
                                TextColor(p.text_main),
                            ));
                            spawn_status_pill(
                                h,
                                fonts,
                                if acc.is_some() {
                                    "Cached"
                                } else {
                                    "Offline-First"
                                },
                                if acc.is_some() {
                                    SemanticTone::Success
                                } else {
                                    SemanticTone::Info
                                },
                            );
                        });
                        c.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: Val::Px(8.0),
                            row_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|grid| {
                            for (action, label, icon) in [
                                (
                                    OutpostAction::OpenCreateInstallModal,
                                    "New Install",
                                    IconKind::Plus,
                                ),
                                (OutpostAction::FetchManifest, "Refresh", IconKind::Refresh),
                                (
                                    OutpostAction::VerifyOrRepairInstallation(inst.id),
                                    "Verify",
                                    IconKind::Check,
                                ),
                                (
                                    OutpostAction::OpenMinecraftDir,
                                    ".minecraft",
                                    IconKind::Folder,
                                ),
                            ] {
                                grid.spawn(Node {
                                    flex_grow: 1.0,
                                    flex_basis: Val::Percent(45.0),
                                    min_width: Val::Px(105.0),
                                    flex_direction: FlexDirection::Column,
                                    ..default()
                                })
                                .with_children(|cell| {
                                    spawn_button(
                                        cell,
                                        fonts,
                                        action,
                                        label,
                                        ButtonVariant::Secondary,
                                        Some(icon),
                                        None,
                                        false,
                                        None,
                                    );
                                });
                            }
                        });
                    });

                    // Real Latest Release Info Card
                    spawn_card(rail, false, 12.0, |c| {
                        c.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|row| {
                            row.spawn(Node {
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(2.0),
                                ..default()
                            })
                            .with_children(|t| {
                                t.spawn((
                                    Text::new(format!(
                                        "Latest Release: {}",
                                        state.latest_release_id()
                                    )),
                                    fonts.label(),
                                    TextColor(p.text_main),
                                ));
                                t.spawn((
                                    Text::new(format!(
                                        "{} local version(s) detected",
                                        state.local_versions.len()
                                    )),
                                    fonts.caption(),
                                    TextColor(p.text_secondary),
                                ));
                            });
                            spawn_button(
                                row,
                                fonts,
                                OutpostAction::SwitchTab(LauncherTab::Changelog),
                                "Changelog",
                                ButtonVariant::Ghost,
                                Some(IconKind::Copy),
                                None,
                                false,
                                None,
                            );
                        });
                    });
                });
        });

    // 3. Bottom Compact Theme Switcher Strip (all 4 selectable visual identities)
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(10.0),
                row_gap: Val::Px(8.0),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_MD),
                ..default()
            },
            BackgroundColor(p.bg_titlebar.with_alpha(0.68)),
            BorderColor::all(p.border_subtle),
        ))
        .with_children(|strip| {
            strip.spawn((
                Text::new("Expedition Palette"),
                fonts.caption(),
                TextColor(p.text_secondary),
            ));
            strip
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(8.0),
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|chips| {
                    let active_preset = state.theme_preset();
                    for preset in ThemePreset::ALL {
                        let is_selected = active_preset == preset;
                        let tp = preset.palette();
                        chips
                            .spawn((
                                Interaction::default(),
                                crate::focus::Focusable::theme_card(),
                                OutpostAction::SetThemePreset(preset.id().to_owned()),
                                ThemePreviewCard {
                                    selected: is_selected,
                                    accent_primary: tp.accent_primary,
                                    accent_hover: tp.accent_hover,
                                    border_subtle: tp.border_subtle,
                                    border_strong: tp.border_strong,
                                    surface_primary: tp.surface_primary,
                                    surface_elevated: tp.surface_elevated,
                                },
                                Node {
                                    height: Val::Px(28.0),
                                    padding: UiRect::horizontal(Val::Px(10.0)),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(6.0),
                                    border: UiRect::all(Val::Px(if is_selected {
                                        1.5
                                    } else {
                                        1.0
                                    })),
                                    border_radius: metrics::radius(metrics::RADIUS_SM),
                                    ..default()
                                },
                                BackgroundColor(tp.surface_primary),
                                BorderColor::all(if is_selected {
                                    tp.accent_primary
                                } else {
                                    tp.border_subtle
                                }),
                            ))
                            .with_children(|chip| {
                                chip.spawn((
                                    Node {
                                        width: Val::Px(9.0),
                                        height: Val::Px(9.0),
                                        border_radius: metrics::radius(99.0),
                                        ..default()
                                    },
                                    BackgroundColor(tp.accent_primary),
                                ));
                                chip.spawn((
                                    Text::new(preset.label()),
                                    fonts.caption(),
                                    TextColor(tp.text_main),
                                ));
                            });
                    }
                });
        });
}

fn build_atlas_canvas(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    let atlas_tex = state
        .bg_atlas_handle
        .as_ref()
        .or(state.bg_castle_handle.as_ref());

    parent
        .spawn((
            Node {
                flex_grow: 2.3,
                flex_basis: Val::Px(540.0),
                min_height: Val::Px(430.0),
                position_type: PositionType::Relative,
                overflow: Overflow::clip(),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_LG),
                ..default()
            },
            BackgroundColor(p.surface_primary),
            BorderColor::all(p.border_strong),
        ))
        .with_children(|canvas| {
            // Illustrated topographic frontier valley artwork
            if let Some(tex) = atlas_tex {
                canvas.spawn((
                    ImageNode {
                        image: tex.clone(),
                        color: p.bg_tint_image,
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

            // Very light theme-harmonized atmospheric veil so pins pop without muddying the art
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(if p.is_light {
                    Color::srgba(0.95, 0.97, 0.99, 0.14)
                } else {
                    Color::srgba(0.02, 0.04, 0.05, 0.14)
                }),
            ));

            // Interactive Waypoint Markers for each real local installation
            for (idx, item) in state
                .config
                .installations
                .iter()
                .take(ATLAS_PINS.len())
                .enumerate()
            {
                let (x_pct, y_pct) = ATLAS_PINS[idx];
                let is_active = item.id == state.config.active_installation_id;
                let is_installed = state.is_version_installed_locally(&item.version_id);
                let pin_bg = if is_active {
                    p.accent_primary
                } else {
                    p.bg_titlebar.with_alpha(0.90)
                };
                let pin_fg = if is_active {
                    p.accent_text_dark
                } else {
                    p.text_main
                };
                let dot_color = if is_active {
                    p.accent_text_dark
                } else if is_installed {
                    p.success
                } else {
                    p.warning
                };

                canvas
                    .spawn((
                        Interaction::default(),
                        crate::focus::Focusable::button(false),
                        OutpostAction::SelectInstallation(item.id),
                        crate::components::StyledButton {
                            variant: if is_active {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Secondary
                            },
                            disabled: false,
                        },
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(x_pct),
                            top: Val::Percent(y_pct),
                            padding: UiRect::axes(Val::Px(11.0), Val::Px(7.0)),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            border: UiRect::all(Val::Px(if is_active { 2.0 } else { 1.0 })),
                            border_radius: metrics::radius(metrics::RADIUS_MD),
                            ..default()
                        },
                        BackgroundColor(pin_bg),
                        BorderColor::all(if is_active {
                            p.accent_hover
                        } else {
                            p.border_strong
                        }),
                    ))
                    .with_children(|pin| {
                        pin.spawn((
                            Node {
                                width: Val::Px(9.0),
                                height: Val::Px(9.0),
                                border_radius: metrics::radius(99.0),
                                flex_shrink: 0.0,
                                ..default()
                            },
                            BackgroundColor(dot_color),
                        ));
                        pin.spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(1.0),
                            ..default()
                        })
                        .with_children(|txt| {
                            txt.spawn((Text::new(&item.name), fonts.label(), TextColor(pin_fg)));
                            txt.spawn((
                                Text::new(&item.version_id),
                                fonts.caption(),
                                TextColor(if is_active {
                                    p.accent_text_dark.with_alpha(0.85)
                                } else {
                                    p.text_secondary
                                }),
                            ));
                        });
                    });
            }

            // Subtle bottom-left legend pill
            canvas
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(14.0),
                        bottom: Val::Px(14.0),
                        padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: metrics::radius(metrics::RADIUS_PILL),
                        ..default()
                    },
                    BackgroundColor(p.bg_titlebar.with_alpha(0.84)),
                    BorderColor::all(p.border_subtle),
                ))
                .with_children(|leg| {
                    leg.spawn((
                        Text::new("Click a landmark to select  ·  Use List for full management"),
                        fonts.caption(),
                        TextColor(p.text_secondary),
                    ));
                });
        });
}

fn build_accessible_list(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    parent
        .spawn(Node {
            flex_grow: 2.3,
            flex_basis: Val::Px(540.0),
            min_height: Val::Px(430.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(10.0),
            ..default()
        })
        .with_children(|list| {
            for item in &state.config.installations {
                let is_active = item.id == state.config.active_installation_id;
                let is_installed = state.is_version_installed_locally(&item.version_id);
                spawn_card(list, is_active, 14.0, |card| {
                    card.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        flex_wrap: FlexWrap::Wrap,
                        row_gap: Val::Px(8.0),
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(3.0),
                            ..default()
                        })
                        .with_children(|meta| {
                            meta.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|t| {
                                t.spawn((
                                    Text::new(&item.name),
                                    fonts.heading_md(),
                                    TextColor(p.text_main),
                                ));
                                spawn_status_pill(
                                    t,
                                    fonts,
                                    if is_active {
                                        "Active"
                                    } else if is_installed {
                                        "Installed"
                                    } else {
                                        "Pending"
                                    },
                                    if is_active {
                                        SemanticTone::Accent
                                    } else if is_installed {
                                        SemanticTone::Success
                                    } else {
                                        SemanticTone::Warning
                                    },
                                );
                            });
                            meta.spawn((
                                Text::new(format!(
                                    "Minecraft {}  ·  {}–{} MB",
                                    item.version_id, item.min_ram_mb, item.max_ram_mb
                                )),
                                fonts.caption(),
                                TextColor(p.text_secondary),
                            ));
                        });
                        row.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|btns| {
                            if !is_active {
                                spawn_button(
                                    btns,
                                    fonts,
                                    OutpostAction::SelectInstallation(item.id),
                                    "Select",
                                    ButtonVariant::Secondary,
                                    Some(IconKind::Check),
                                    None,
                                    false,
                                    None,
                                );
                            }
                            spawn_button(
                                btns,
                                fonts,
                                OutpostAction::DuplicateInstallation(item.id),
                                "Duplicate",
                                ButtonVariant::Secondary,
                                Some(IconKind::Copy),
                                None,
                                false,
                                None,
                            );
                        });
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::format_hero_title;

    #[test]
    fn hero_title_avoids_duplicate_version_without_false_matches() {
        assert_eq!(format_hero_title("Detected 26.3", "26.3"), "Detected 26.3");
        assert_eq!(
            format_hero_title("Fabric (1.21.4) Profile", "1.21.4"),
            "Fabric (1.21.4) Profile"
        );
        assert_eq!(
            format_hero_title("Latest Release", "26.4.1"),
            "Latest Release  —  26.4.1"
        );
        assert_eq!(
            format_hero_title("Detected 26.30", "26.3"),
            "Detected 26.30  —  26.3"
        );
        assert_eq!(
            format_hero_title("My World 1.21", "1.21.4"),
            "My World 1.21  —  1.21.4"
        );
    }
}
