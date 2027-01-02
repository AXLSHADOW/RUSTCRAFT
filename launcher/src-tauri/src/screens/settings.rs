//! Settings screen: Game Settings, Display Settings, Launcher Settings, and Storage & Maintenance.

use bevy::prelude::*;
use outpost_launcher_core::config::WindowMode;
use outpost_launcher_core::java_runtime::format_display_path;

use crate::components::{
    spawn_button, spawn_card, spawn_input_field, spawn_progress_bar, spawn_section_header,
    spawn_status_pill, spawn_toggle_switch, ButtonVariant, IconKind, SemanticTone,
    ThemePreviewCard,
};
use crate::state::{FocusedInput, JavaRuntimeStatus, OutpostAction, OutpostLauncherState};
use crate::theme::{metrics, OutpostFonts, ThemePreset};

pub fn build_settings_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    spawn_section_header(
        parent,
        fonts,
        "Settings",
        Some("All changes are validated and saved automatically to outpost_config.json."),
    );

    let inst = state.config.active_installation();

    // 1. Game Settings
    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Game Settings"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));
        card.spawn((
            Text::new(format!("Applies to active installation: {}", inst.name)),
            fonts.caption(),
            TextColor(p.text_muted),
        ));

        // RAM Slider / Presets
        let ram_frac = (inst.max_ram_mb as f32 - 1024.0) / (16_384.0 - 1024.0);
        spawn_progress_bar(
            card,
            fonts,
            &format!(
                "Maximum Memory Allocation: {} MB (Min {} MB)",
                inst.max_ram_mb, inst.min_ram_mb
            ),
            ram_frac,
            SemanticTone::Accent,
        );
        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|row| {
            spawn_button(
                row,
                fonts,
                OutpostAction::RamDown,
                "- 512 MB",
                ButtonVariant::Secondary,
                None,
                None,
                false,
                None,
            );
            spawn_button(
                row,
                fonts,
                OutpostAction::RamUp,
                "+ 512 MB",
                ButtonVariant::Secondary,
                None,
                None,
                false,
                None,
            );
            for gb in [2048u32, 4096, 6144, 8192] {
                spawn_button(
                    row,
                    fonts,
                    OutpostAction::SetRamPreset(gb),
                    &format!("{} GB", gb / 1024),
                    if inst.max_ram_mb == gb {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    None,
                    None,
                    false,
                    None,
                );
            }
        });

        // Java Runtime (Consistent with Play, Installations, and Diagnostics)
        let active_ver = state.config.active_installation().version_id.clone();
        let java_status = state.java_status_for_version(&active_ver);
        let is_scanning = matches!(java_status, JavaRuntimeStatus::Scanning);
        card.spawn(Node {
            width: Val::Percent(100.0),
            padding: UiRect::top(Val::Px(6.0)),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|java_col| {
            java_col
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    flex_wrap: FlexWrap::Wrap,
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|hdr| {
                    hdr.spawn((
                        Text::new("Java Runtime"),
                        fonts.label(),
                        TextColor(p.text_main),
                    ));
                    match &java_status {
                        JavaRuntimeStatus::NotChecked => {
                            spawn_status_pill(hdr, fonts, "Not Checked", SemanticTone::Neutral);
                        }
                        JavaRuntimeStatus::Scanning => {
                            spawn_status_pill(hdr, fonts, "Scanning...", SemanticTone::Info);
                        }
                        JavaRuntimeStatus::Downloading { .. } => {
                            spawn_status_pill(hdr, fonts, "Downloading", SemanticTone::Info);
                        }
                        JavaRuntimeStatus::Ready { runtime, .. } => {
                            spawn_status_pill(
                                hdr,
                                fonts,
                                &format!(
                                    "Ready — Java {} ({})",
                                    runtime.major_version, runtime.vendor
                                ),
                                SemanticTone::Success,
                            );
                        }
                        JavaRuntimeStatus::Incompatible {
                            installed,
                            required_major,
                        } => {
                            spawn_status_pill(
                                hdr,
                                fonts,
                                &format!(
                                    "Incompatible (Java {} < {}+)",
                                    installed.major_version, required_major
                                ),
                                SemanticTone::Warning,
                            );
                        }
                        JavaRuntimeStatus::Missing { .. } => {
                            spawn_status_pill(hdr, fonts, "Missing", SemanticTone::Error);
                        }
                    }
                });

            let path_text = state
                .java_runtimes
                .get(state.selected_java_idx)
                .map(|j| format_display_path(&j.path))
                .unwrap_or_else(|| {
                    "No compatible Java executable found in JAVA_HOME, PATH, or Program Files."
                        .into()
                });
            java_col.spawn((
                Text::new(path_text),
                fonts.mono_sm(),
                TextColor(p.text_muted),
            ));

            java_col
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(8.0),
                    flex_wrap: FlexWrap::Wrap,
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|row| {
                    spawn_button(
                        row,
                        fonts,
                        OutpostAction::DetectJavaRuntimes,
                        if is_scanning {
                            "Scanning..."
                        } else {
                            "Detect Java"
                        },
                        ButtonVariant::Secondary,
                        Some(IconKind::Refresh),
                        None,
                        is_scanning,
                        None,
                    );
                    if state.java_runtimes.len() > 1 {
                        spawn_button(
                            row,
                            fonts,
                            OutpostAction::CycleJavaRuntime,
                            "Cycle Java",
                            ButtonVariant::Secondary,
                            None,
                            None,
                            false,
                            None,
                        );
                    }
                    for entry in outpost_launcher_core::java_runtime::build_java_catalogue(
                        &state.java_runtimes,
                    )
                    .into_iter()
                    .filter(|e| e.installed || e.managed_download_supported)
                    {
                        let label = if entry.installed {
                            format!("Java {} (Installed)", entry.major_version)
                        } else {
                            format!("Download Java {}", entry.major_version)
                        };
                        spawn_button(
                            row,
                            fonts,
                            OutpostAction::DownloadRequiredJava(entry.major_version),
                            &label,
                            ButtonVariant::Secondary,
                            None,
                            None,
                            state.java_download_in_progress,
                            Some(&format!(
                                "{} Java {} (LTS) — {}",
                                entry.distribution.label(),
                                entry.major_version,
                                entry.recommended_for
                            )),
                        );
                    }
                    if state.java_download_in_progress {
                        spawn_button(
                            row,
                            fonts,
                            OutpostAction::CancelJavaDownload,
                            "Cancel Download",
                            ButtonVariant::Danger,
                            Some(IconKind::Close),
                            None,
                            false,
                            None,
                        );
                    }
                });

            if let Some(ref prog) = state.java_download_progress {
                let frac = prog
                    .total_bytes
                    .filter(|t| *t > 0)
                    .map(|t| prog.bytes_downloaded as f32 / t as f32)
                    .unwrap_or(0.0);
                spawn_progress_bar(
                    java_col,
                    fonts,
                    &format!(
                        "{} ({:.1} MB)",
                        prog.stage,
                        prog.bytes_downloaded as f64 / (1024.0 * 1024.0)
                    ),
                    frac,
                    SemanticTone::Info,
                );
            }

            spawn_toggle_switch(
                java_col,
                fonts,
                OutpostAction::ToggleAutoJava,
                "Automatic Java Version Selection",
                "Automatically pick the best compatible Java runtime for each Minecraft version.",
                state.config.auto_java_selection,
            );

            for rt in &state.java_runtimes {
                java_col
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            flex_wrap: FlexWrap::Wrap,
                            row_gap: Val::Px(4.0),
                            border_radius: metrics::radius(metrics::RADIUS_SM),
                            ..default()
                        },
                        BackgroundColor(p.surface_elevated),
                    ))
                    .with_children(|item| {
                        item.spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(2.0),
                            ..default()
                        })
                        .with_children(|info| {
                            info.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|top| {
                                top.spawn((
                                    Text::new(format!(
                                        "Java {} · {} ({})",
                                        rt.major_version, rt.vendor, rt.arch
                                    )),
                                    fonts.body_sm(),
                                    TextColor(p.text_main),
                                ));
                                if rt.managed_by_outpost {
                                    spawn_status_pill(
                                        top,
                                        fonts,
                                        "OUTPOST Managed",
                                        SemanticTone::Accent,
                                    );
                                }
                            });
                            info.spawn((
                                Text::new(format_display_path(&rt.path)),
                                fonts.caption(),
                                TextColor(p.text_muted),
                            ));
                        });
                        if rt.managed_by_outpost {
                            spawn_button(
                                item,
                                fonts,
                                OutpostAction::RequestRemoveManagedJava(
                                    rt.path.clone(),
                                    rt.major_version,
                                ),
                                "Remove",
                                ButtonVariant::Danger,
                                Some(IconKind::Trash),
                                None,
                                false,
                                Some("Remove OUTPOST-managed Java runtime"),
                            );
                        }
                    });
            }
        });

        // JVM Arguments
        spawn_input_field(
            card,
            fonts,
            FocusedInput::SettingsJvmArgs,
            "Extra JVM Arguments (space-separated, validated)",
            &state.settings_jvm_args,
            "-XX:+UseG1GC -XX:+UnlockExperimentalVMOptions",
            state.focused_input == FocusedInput::SettingsJvmArgs,
        );
        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|r| {
            spawn_button(
                r,
                fonts,
                OutpostAction::ApplyJvmArgs,
                "Save JVM Args",
                ButtonVariant::Secondary,
                Some(IconKind::Check),
                None,
                false,
                None,
            );
        });

        // Game Directory
        spawn_input_field(
            card,
            fonts,
            FocusedInput::SettingsGameDir,
            "Custom Game Directory (leave empty for default .minecraft)",
            &state.settings_game_dir,
            &state.mc_root_dir.display().to_string(),
            state.focused_input == FocusedInput::SettingsGameDir,
        );
        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(8.0),
            flex_wrap: FlexWrap::Wrap,
            ..default()
        })
        .with_children(|r| {
            spawn_button(
                r,
                fonts,
                OutpostAction::ApplyGameDir,
                "Save Game Dir",
                ButtonVariant::Secondary,
                Some(IconKind::Check),
                None,
                false,
                None,
            );
            spawn_button(
                r,
                fonts,
                OutpostAction::ResetGameDir,
                "Use Default",
                ButtonVariant::Secondary,
                None,
                None,
                false,
                None,
            );
        });
    });

    // 2. Display Settings
    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Display Settings"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));

        let mode_label = match state.config.window_mode {
            WindowMode::Windowed => "Windowed",
            WindowMode::Borderless => "Borderless",
            WindowMode::Maximized => "Maximized",
        };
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
            row.spawn((
                Text::new(format!(
                    "Launcher Window Mode: {mode_label}  |  Game Resolution: {}x{}",
                    inst.resolution.0, inst.resolution.1
                )),
                fonts.body(),
                TextColor(p.text_secondary),
            ));
            spawn_button(
                row,
                fonts,
                OutpostAction::CycleWindowMode,
                &format!("Mode: {mode_label}"),
                ButtonVariant::Secondary,
                None,
                None,
                false,
                None,
            );
        });

        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|row| {
            for (w, h) in [(1280, 720), (1366, 768), (1600, 900), (1920, 1080)] {
                let active = inst.resolution == (w, h);
                spawn_button(
                    row,
                    fonts,
                    OutpostAction::SetResolutionPreset(w, h),
                    &format!("{w}x{h}"),
                    if active {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    None,
                    None,
                    false,
                    None,
                );
            }
        });
    });

    // 3. Launcher Settings
    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Launcher Settings"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));

        spawn_toggle_switch(
            card,
            fonts,
            OutpostAction::ToggleSnapshots,
            "Show Minecraft Snapshots",
            "Include experimental Mojang snapshot builds in the version browser.",
            state.config.show_snapshots,
        );
        spawn_toggle_switch(
            card,
            fonts,
            OutpostAction::ToggleDiagnostics,
            "Diagnostic Logging",
            "Write redacted launcher and game logs to %APPDATA%\\.outpost\\logs.",
            state.config.diagnostic_logging,
        );
        spawn_toggle_switch(
            card,
            fonts,
            OutpostAction::ToggleCloseOnExit,
            "Close Launcher After Game Exit",
            "Track launcher exit preference in outpost_config.json.",
            state.config.close_launcher_on_exit,
        );
        spawn_toggle_switch(
            card,
            fonts,
            OutpostAction::ToggleReducedMotion,
            "Reduced Motion",
            "Minimize subtle UI animations and spinner motion.",
            state.reduced_motion,
        );
        spawn_toggle_switch(
            card,
            fonts,
            OutpostAction::ToggleSubtleTextures,
            "Subtle Background Depth",
            "Enable subtle surface elevation and accent depth across screens.",
            state.config.subtle_textures,
        );

        card.spawn((
            Text::new("Launcher Theme"),
            fonts.label(),
            TextColor(crate::theme::active().text_main),
        ));
        card.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(10.0),
            row_gap: Val::Px(10.0),
            ..default()
        })
        .with_children(|themes| {
            let active_theme = state.theme_preset();
            for preset in ThemePreset::ALL {
                let is_selected = active_theme == preset;
                let tp = preset.palette();
                themes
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
                            flex_grow: 1.0,
                            flex_basis: Val::Px(170.0),
                            min_width: Val::Px(160.0),
                            padding: UiRect::all(Val::Px(10.0)),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(8.0),
                            border: UiRect::all(Val::Px(if is_selected { 2.0 } else { 1.0 })),
                            border_radius: metrics::radius(metrics::RADIUS_MD),
                            ..default()
                        },
                        BackgroundColor(tp.surface_primary),
                        BorderColor::all(if is_selected {
                            tp.accent_primary
                        } else {
                            tp.border_subtle
                        }),
                    ))
                    .with_children(|tile| {
                        // Color swatch preview strip
                        tile.spawn(Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(18.0),
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|sw| {
                            for c in [
                                tp.bg_main,
                                tp.bg_sidebar,
                                tp.surface_elevated,
                                tp.accent_primary,
                            ] {
                                sw.spawn((
                                    Node {
                                        flex_grow: 1.0,
                                        height: Val::Percent(100.0),
                                        border_radius: metrics::radius(4.0),
                                        ..default()
                                    },
                                    BackgroundColor(c),
                                ));
                            }
                        });
                        tile.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|row| {
                            row.spawn((
                                Text::new(preset.label()),
                                fonts.label(),
                                TextColor(tp.text_main),
                            ));
                            if is_selected {
                                row.spawn((
                                    Text::new("Active"),
                                    fonts.caption(),
                                    TextColor(tp.accent_primary),
                                ));
                            }
                        });
                        tile.spawn((
                            Text::new(preset.description()),
                            fonts.caption(),
                            TextColor(tp.text_secondary),
                        ));
                    });
            }
        });
    });

    // 4. Storage & Maintenance
    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Storage & Maintenance"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));

        card.spawn((
            Text::new(format!(
                "Minecraft Root: {}\nManaged Java Runtimes: {}\nOUTPOST Config: {}",
                state.mc_root_dir.display(),
                state.runtimes_dir.display(),
                state.config_dir.display()
            )),
            fonts.mono_sm(),
            TextColor(p.text_muted),
        ));

        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|row| {
            spawn_button(
                row,
                fonts,
                OutpostAction::OpenMinecraftDir,
                ".minecraft",
                ButtonVariant::Secondary,
                Some(IconKind::Folder),
                None,
                false,
                None,
            );
            spawn_button(
                row,
                fonts,
                OutpostAction::OpenOutpostDir,
                "Config Dir",
                ButtonVariant::Secondary,
                Some(IconKind::Folder),
                None,
                false,
                None,
            );
            spawn_button(
                row,
                fonts,
                OutpostAction::ClearDownloadCache,
                "Clear Logs",
                ButtonVariant::Secondary,
                Some(IconKind::Trash),
                None,
                false,
                None,
            );
            spawn_button(
                row,
                fonts,
                OutpostAction::RequestResetSettings,
                "Reset",
                ButtonVariant::Danger,
                Some(IconKind::Refresh),
                None,
                false,
                Some("Reset launcher preferences while keeping accounts and installations"),
            );
        });
    });
}
