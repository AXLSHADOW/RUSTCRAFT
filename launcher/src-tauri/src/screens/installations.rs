//! Installations screen: Profile management, single-source-of-truth versions, and Mojang browser.

use bevy::prelude::*;
use outpost_launcher_core::java_runtime::{
    estimate_required_java_major, select_compatible_runtime,
};
use outpost_launcher_core::minecraft::{VersionCategoryFilter, VersionKind};

use crate::components::{
    spawn_button, spawn_card, spawn_input_field, spawn_section_header, spawn_status_pill,
    ButtonVariant, IconKind, SemanticTone,
};
use crate::state::{FocusedInput, JavaRuntimeStatus, OutpostAction, OutpostLauncherState};
use crate::theme::{metrics, OutpostFonts};

pub fn build_installations_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    // Header + Actions
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            flex_wrap: FlexWrap::Wrap,
            row_gap: Val::Px(10.0),
            ..default()
        })
        .with_children(|hdr| {
            hdr.spawn(Node {
                flex_grow: 1.0,
                flex_basis: Val::Px(300.0),
                ..default()
            })
            .with_children(|left| {
                spawn_section_header(
                    left,
                    fonts,
                    "Installations & Versions",
                    Some("Manage Minecraft profiles and browse Mojang releases."),
                );
            });

            hdr.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(8.0),
                flex_wrap: FlexWrap::Wrap,
                ..default()
            })
            .with_children(|btns| {
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::FetchManifest,
                    "Refresh",
                    ButtonVariant::Secondary,
                    Some(IconKind::Refresh),
                    None,
                    false,
                    Some("Fetch latest official manifest from Mojang"),
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::OpenCreateInstallModal,
                    "New Install",
                    ButtonVariant::Primary,
                    Some(IconKind::Plus),
                    None,
                    false,
                    None,
                );
            });
        });

    // Official Latest Release & Snapshot Summary Strip (Single Source of Truth)
    spawn_card(parent, false, 14.0, |strip| {
        strip
            .spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(8.0),
                column_gap: Val::Px(16.0),
                ..default()
            })
            .with_children(|row| {
                row.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(16.0),
                    flex_wrap: FlexWrap::Wrap,
                    ..default()
                })
                .with_children(|info| {
                    info.spawn((
                        Text::new(format!("Latest Release: {}", state.latest_release_id())),
                        fonts.label(),
                        TextColor(p.accent_primary),
                    ));
                    if state.config.show_snapshots {
                        info.spawn((
                            Text::new(format!("Latest Snapshot: {}", state.latest_snapshot_id())),
                            fonts.body_sm(),
                            TextColor(p.info),
                        ));
                    }
                    info.spawn((
                        Text::new(format!(
                            "Active: {} ({})",
                            state.config.active_installation().name,
                            state.config.active_installation().version_id
                        )),
                        fonts.body_sm(),
                        TextColor(p.text_secondary),
                    ));
                });

                spawn_button(
                    row,
                    fonts,
                    OutpostAction::ToggleSnapshots,
                    if state.config.show_snapshots {
                        "Snapshots: Shown"
                    } else {
                        "Snapshots: Hidden"
                    },
                    ButtonVariant::Secondary,
                    None,
                    None,
                    false,
                    None,
                );
            });
    });

    // Saved Installations List
    parent.spawn((
        Text::new("Your Installations"),
        fonts.heading_md(),
        TextColor(p.text_main),
    ));

    let can_delete = state.config.installations.len() > 1;
    for inst in &state.config.installations {
        let is_active = inst.id == state.config.active_installation_id;
        let installed = state.is_version_installed_locally(&inst.version_id);
        let kind = state.version_kind_label(&inst.version_id);
        let java_status = state.java_status_for_version(&inst.version_id);
        let (java_pill_text, java_pill_tone) = match &java_status {
            JavaRuntimeStatus::NotChecked => ("Java: Not Checked", SemanticTone::Neutral),
            JavaRuntimeStatus::Scanning => ("Java: Scanning...", SemanticTone::Info),
            JavaRuntimeStatus::Downloading { .. } => ("Java: Downloading", SemanticTone::Info),
            JavaRuntimeStatus::Ready { .. } => ("Java Ready", SemanticTone::Success),
            JavaRuntimeStatus::Incompatible { .. } => ("Java Incompatible", SemanticTone::Warning),
            JavaRuntimeStatus::Missing { .. } => ("Java Missing", SemanticTone::Error),
        };

        parent
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    padding: UiRect::all(Val::Px(14.0)),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(12.0),
                    row_gap: Val::Px(10.0),
                    border: UiRect::all(Val::Px(if is_active { 1.5 } else { 1.0 })),
                    border_radius: metrics::radius(metrics::RADIUS_MD),
                    ..default()
                },
                BackgroundColor(if is_active {
                    p.surface_elevated
                } else {
                    p.surface_primary
                }),
                BorderColor::all(if is_active {
                    p.accent_primary.with_alpha(0.75)
                } else {
                    p.border_subtle
                }),
            ))
            .with_children(|row| {
                row.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|info| {
                    info.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        flex_wrap: FlexWrap::Wrap,
                        ..default()
                    })
                    .with_children(|title_row| {
                        title_row.spawn((
                            Text::new(&inst.name),
                            fonts.heading_md(),
                            TextColor(p.text_main),
                        ));
                        spawn_status_pill(
                            title_row,
                            fonts,
                            &format!("{} · {kind}", inst.version_id),
                            if is_active {
                                SemanticTone::Accent
                            } else {
                                SemanticTone::Neutral
                            },
                        );
                        spawn_status_pill(
                            title_row,
                            fonts,
                            if installed {
                                "Installed"
                            } else {
                                "Not Installed"
                            },
                            if installed {
                                SemanticTone::Success
                            } else {
                                SemanticTone::Warning
                            },
                        );
                        spawn_status_pill(title_row, fonts, java_pill_text, java_pill_tone);
                    });

                    let req_java = state.required_java_for_version(&inst.version_id);
                    let runtime_desc = select_compatible_runtime(&state.java_runtimes, req_java)
                        .map(|r| format!("Java {} ({})", r.major_version, r.vendor))
                        .unwrap_or_else(|| format!("Java {req_java}+ required (missing)"));
                    let game_dir_desc = inst
                        .game_dir
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| state.mc_root_dir.display().to_string());
                    let verified_desc = if inst.last_verified_unix.is_some() {
                        "Verified"
                    } else if installed {
                        "Installed locally"
                    } else {
                        "Not verified"
                    };

                    info.spawn((
                        Text::new(format!(
                            "Memory: {}–{} MB · Runtime: {runtime_desc} · Status: {verified_desc}",
                            inst.min_ram_mb, inst.max_ram_mb
                        )),
                        fonts.caption(),
                        TextColor(p.text_muted),
                    ));
                    info.spawn((
                        Text::new(format!("Directory: {game_dir_desc}")),
                        fonts.caption(),
                        TextColor(p.text_muted),
                    ));
                });

                let req_java = state.required_java_for_version(&inst.version_id);
                row.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(8.0),
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|btns| {
                    if !is_active {
                        spawn_button(
                            btns,
                            fonts,
                            OutpostAction::SelectInstallation(inst.id),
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
                        OutpostAction::VerifyOrRepairInstallation(inst.id),
                        if installed { "Verify" } else { "Install" },
                        if is_active {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        },
                        Some(IconKind::Check),
                        None,
                        state.launch_phase.is_busy(),
                        Some("Download or verify all SHA-1 checksums for this version"),
                    );
                    if !matches!(java_status, JavaRuntimeStatus::Ready { .. }) {
                        spawn_button(
                            btns,
                            fonts,
                            OutpostAction::DownloadRequiredJava(req_java),
                            &format!("Get Java {req_java}"),
                            ButtonVariant::Secondary,
                            Some(IconKind::Refresh),
                            None,
                            state.java_download_in_progress,
                            Some(&format!("Download Eclipse Temurin Java {req_java}")),
                        );
                    }
                    spawn_button(
                        btns,
                        fonts,
                        OutpostAction::OpenMinecraftDir,
                        "Open Dir",
                        ButtonVariant::Secondary,
                        Some(IconKind::Folder),
                        None,
                        false,
                        None,
                    );
                    spawn_button(
                        btns,
                        fonts,
                        OutpostAction::DuplicateInstallation(inst.id),
                        "Duplicate",
                        ButtonVariant::Secondary,
                        Some(IconKind::Copy),
                        None,
                        false,
                        Some("Duplicate this installation profile"),
                    );
                    spawn_button(
                        btns,
                        fonts,
                        OutpostAction::RequestDeleteInstallation(inst.id),
                        "Delete",
                        ButtonVariant::Danger,
                        Some(IconKind::Trash),
                        None,
                        !can_delete,
                        if can_delete {
                            Some("Delete this installation profile and unused version files")
                        } else {
                            Some("Cannot delete the last remaining installation")
                        },
                    );
                });
            });
    }

    // Official Mojang Version Catalogue
    parent.spawn((
        Text::new("Official Mojang Version Catalogue"),
        fonts.heading_md(),
        TextColor(p.text_main),
    ));

    // Category filter strip (Releases, Snapshots, Old Beta, Old Alpha, All)
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|filters| {
            for cat in [
                VersionCategoryFilter::Releases,
                VersionCategoryFilter::Snapshots,
                VersionCategoryFilter::OldBeta,
                VersionCategoryFilter::OldAlpha,
                VersionCategoryFilter::All,
            ] {
                spawn_button(
                    filters,
                    fonts,
                    OutpostAction::SetVersionCategory(cat),
                    cat.label(),
                    if state.version_category == cat {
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

    spawn_input_field(
        parent,
        fonts,
        FocusedInput::VersionSearch,
        "",
        &state.version_search,
        "Filter official versions (e.g. 1.21, 1.8.9, b1.7.3, a1.2.6, 24w)...",
        state.focused_input == FocusedInput::VersionSearch,
    );

    if let Some(ref manifest) = state.manifest {
        let query = state.version_search.trim().to_ascii_lowercase();
        let all_matching: Vec<_> = manifest
            .filtered_by_category(state.version_category)
            .into_iter()
            .filter(|v| query.is_empty() || v.id.to_ascii_lowercase().contains(&query))
            .collect();
        let total_matching = all_matching.len();
        let visible: Vec<_> = all_matching
            .into_iter()
            .take(state.version_show_limit)
            .collect();

        spawn_card(parent, false, 10.0, |list| {
            list.spawn((
                Text::new(format!(
                    "Showing {} of {} official {} entries",
                    visible.len(),
                    total_matching,
                    state.version_category.label()
                )),
                fonts.caption(),
                TextColor(p.text_muted),
            ));

            if visible.is_empty() {
                list.spawn((
                    Text::new("No Minecraft versions match your filter."),
                    fonts.body_sm(),
                    TextColor(p.text_muted),
                ));
            } else {
                for v in visible {
                    let is_selected = state.config.active_installation().version_id == v.id;
                    let is_installed = state.is_version_installed_locally(&v.id);
                    let req_java = estimate_required_java_major(&v.id);
                    let release_date = v.release_time.get(..10).unwrap_or("");
                    let kind_str = match v.kind {
                        VersionKind::Release => "Release",
                        VersionKind::Snapshot => "Snapshot",
                        VersionKind::OldBeta => "Old Beta",
                        VersionKind::OldAlpha => "Old Alpha",
                        VersionKind::Unknown => "Other",
                    };
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(8.0)),
                            flex_direction: FlexDirection::Row,
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            flex_wrap: FlexWrap::Wrap,
                            row_gap: Val::Px(6.0),
                            border_radius: metrics::radius(metrics::RADIUS_SM),
                            ..default()
                        },
                        BackgroundColor(if is_selected {
                            p.accent_subtle_bg
                        } else {
                            p.surface_elevated
                        }),
                    ))
                    .with_children(|item| {
                        item.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: Val::Px(8.0),
                            row_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|l| {
                            l.spawn((Text::new(&v.id), fonts.label(), TextColor(p.text_main)));
                            spawn_status_pill(
                                l,
                                fonts,
                                kind_str,
                                if v.kind == VersionKind::Release {
                                    SemanticTone::Success
                                } else {
                                    SemanticTone::Info
                                },
                            );
                            if is_installed {
                                spawn_status_pill(l, fonts, "Installed", SemanticTone::Accent);
                            }
                            l.spawn((
                                Text::new(format!("Java {req_java} · {release_date}")),
                                fonts.caption(),
                                TextColor(p.text_muted),
                            ));
                        });

                        item.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|r| {
                            spawn_button(
                                r,
                                fonts,
                                OutpostAction::SelectManifestVersion(v.id.clone()),
                                if is_selected {
                                    "Active"
                                } else {
                                    "Select Version"
                                },
                                if is_selected {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Secondary
                                },
                                None,
                                None,
                                is_selected,
                                Some("Set this official version as your active installation"),
                            );
                        });
                    });
                }

                if total_matching > state.version_show_limit {
                    spawn_button(
                        list,
                        fonts,
                        OutpostAction::LoadMoreVersions,
                        &format!(
                            "Show More Versions ({} remaining)",
                            total_matching - state.version_show_limit
                        ),
                        ButtonVariant::Secondary,
                        None,
                        None,
                        false,
                        None,
                    );
                }
            }
        });
    } else {
        spawn_card(parent, false, 14.0, |c| {
            c.spawn((
                Text::new(
                    "Fetching official version manifest from Mojang... Click 'Refresh' if offline.",
                ),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
        });
    }
}
