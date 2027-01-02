//! Logs & Diagnostics screen: System summary, redacted log viewer, and report export.

use bevy::prelude::*;
use outpost_launcher_core::java_runtime::format_display_path;
use outpost_shared::OUTPOST_VERSION;

use crate::components::{
    spawn_button, spawn_card, spawn_section_header, spawn_status_pill, ButtonVariant, IconKind,
    SemanticTone,
};
use crate::state::{JavaRuntimeStatus, LauncherTab, OutpostAction, OutpostLauncherState};
use crate::theme::{metrics, OutpostFonts};

pub fn build_logs_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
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
                flex_basis: Val::Px(280.0),
                ..default()
            })
            .with_children(|left| {
                spawn_section_header(
                    left,
                    fonts,
                    "Logs & Diagnostics",
                    Some("All diagnostic outputs automatically redact OAuth tokens and secrets."),
                );
            });

            hdr.spawn(Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(8.0),
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|btns| {
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::RefreshLogs,
                    "Refresh",
                    ButtonVariant::Secondary,
                    Some(IconKind::Refresh),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::ScanInstallationHealth,
                    "Scan",
                    ButtonVariant::Secondary,
                    Some(IconKind::Search),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::AnalyzeLatestCrash,
                    "Analyze Crash",
                    ButtonVariant::Secondary,
                    Some(IconKind::Alert),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::CopyDiagnostics,
                    "Copy Report",
                    ButtonVariant::Secondary,
                    Some(IconKind::Copy),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::OpenLogsDir,
                    "Open Logs",
                    ButtonVariant::Secondary,
                    Some(IconKind::Folder),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::ExportDiagnosticReport,
                    "Export Report",
                    ButtonVariant::Primary,
                    Some(IconKind::External),
                    None,
                    false,
                    None,
                );
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::ClearDiagnosticHistory,
                    "Clear History",
                    ButtonVariant::Danger,
                    Some(IconKind::Trash),
                    None,
                    false,
                    None,
                );
            });
        });

    // Environment Summary Card
    let inst = state.config.active_installation();
    let java_summary = state
        .java_runtimes
        .get(state.selected_java_idx)
        .map(|j| {
            format!(
                "Java {} ({})",
                j.major_version,
                format_display_path(&j.path)
            )
        })
        .unwrap_or_else(|| "None detected".into());
    let auth_summary = match state.accounts.active() {
        Some(a) => format!("Signed in as {} ({})", a.username, a.uuid),
        None => "Not signed in".into(),
    };

    spawn_card(parent, false, 16.0, |card| {
        card.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|top| {
            top.spawn((
                Text::new("Environment Snapshot"),
                fonts.heading_md(),
                TextColor(p.text_main),
            ));
            spawn_status_pill(
                top,
                fonts,
                if state.config.diagnostic_logging {
                    "Logging Enabled"
                } else {
                    "Logging Disabled"
                },
                if state.config.diagnostic_logging {
                    SemanticTone::Success
                } else {
                    SemanticTone::Warning
                },
            );
        });

        card.spawn((
            Text::new(format!(
                "Launcher: OUTPOST v{OUTPOST_VERSION}  |  OS: {} ({})\n\
                 Installation: {} ({})  |  Process: {:?}\n\
                 Java: {java_summary}\n\
                 Account: {auth_summary}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                inst.name,
                inst.version_id,
                state.process.state(),
            )),
            fonts.mono_sm(),
            TextColor(p.text_secondary),
        ));

        let java_status = state.java_status_for_version(&inst.version_id);
        let (java_pill_text, java_pill_tone) = match &java_status {
            JavaRuntimeStatus::NotChecked => ("Java: Not Checked", SemanticTone::Neutral),
            JavaRuntimeStatus::Scanning => ("Java: Scanning...", SemanticTone::Info),
            JavaRuntimeStatus::Downloading { .. } => ("Java: Downloading", SemanticTone::Info),
            JavaRuntimeStatus::Ready { .. } => ("Java: Compatible", SemanticTone::Success),
            JavaRuntimeStatus::Incompatible { .. } => ("Java: Incompatible", SemanticTone::Warning),
            JavaRuntimeStatus::Missing { .. } => ("Java: Missing", SemanticTone::Error),
        };
        let installed = state.is_version_installed_locally(&inst.version_id);
        let has_account = state.accounts.active().is_some();
        let has_manifest = state.manifest.is_some();

        card.spawn(Node {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: Val::Px(8.0),
            row_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|pills| {
            spawn_status_pill(pills, fonts, "Launcher: Ready", SemanticTone::Success);
            spawn_status_pill(pills, fonts, java_pill_text, java_pill_tone);
            spawn_status_pill(
                pills,
                fonts,
                if has_account {
                    "Account: Signed In"
                } else {
                    "Account: Not Signed In"
                },
                if has_account {
                    SemanticTone::Success
                } else {
                    SemanticTone::Warning
                },
            );
            spawn_status_pill(
                pills,
                fonts,
                if installed {
                    "Install: Local"
                } else {
                    "Install: Pending"
                },
                if installed {
                    SemanticTone::Success
                } else {
                    SemanticTone::Info
                },
            );
            spawn_status_pill(
                pills,
                fonts,
                if has_manifest {
                    "Network: Mojang OK"
                } else {
                    "Network: Unverified"
                },
                if has_manifest {
                    SemanticTone::Success
                } else {
                    SemanticTone::Neutral
                },
            );
        });

        if let Some(ref scan) = state.install_scan_summary {
            card.spawn((
                Text::new(format!("Health Scan: {scan}")),
                fonts.body_sm(),
                TextColor(p.info),
            ));
        }
    });

    // Human-Readable Diagnosis Card
    if let Some(ref diag) = state.last_diagnosis {
        spawn_card(parent, true, 16.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Text::new(format!("Diagnosis: {}", diag.category)),
                    fonts.heading_md(),
                    TextColor(p.text_main),
                ));
                spawn_status_pill(
                    top,
                    fonts,
                    &format!("Confidence: {}", diag.confidence),
                    if diag.confidence == "High" {
                        SemanticTone::Error
                    } else {
                        SemanticTone::Warning
                    },
                );
            });
            card.spawn((
                Text::new(format!("Explanation: {}", diag.summary)),
                fonts.body(),
                TextColor(p.text_secondary),
            ));
            card.spawn((
                Text::new(format!("Recommended fix: {}", diag.suggested_action)),
                fonts.body_sm(),
                TextColor(p.accent_primary),
            ));
            card.spawn(Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|actions| {
                if !state.has_compatible_java_for(&inst.version_id) {
                    let req = state.required_java_for_version(&inst.version_id);
                    spawn_button(
                        actions,
                        fonts,
                        OutpostAction::DownloadRequiredJava(req),
                        &format!("Download Java {req}"),
                        ButtonVariant::Primary,
                        None,
                        None,
                        state.java_download_in_progress,
                        None,
                    );
                }
                spawn_button(
                    actions,
                    fonts,
                    OutpostAction::InstallSelectedVersion,
                    "Verify",
                    ButtonVariant::Secondary,
                    None,
                    None,
                    state.launch_phase.is_busy(),
                    None,
                );
                if state.accounts.active().is_none() {
                    spawn_button(
                        actions,
                        fonts,
                        OutpostAction::SwitchTab(LauncherTab::Accounts),
                        "Open Accounts",
                        ButtonVariant::Secondary,
                        None,
                        None,
                        false,
                        None,
                    );
                }
            });
        });
    }

    // Formatted Log Output Card
    spawn_card(parent, false, 16.0, |card| {
        card.spawn((
            Text::new("Latest Launcher Log"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));

        let log_lines: Vec<String> = state
            .diagnostics
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.launcher_log_path()).ok())
            .map(|raw| {
                let all: Vec<String> = raw.lines().map(|l| l.to_owned()).collect();
                let start = all.len().saturating_sub(28);
                all[start..].to_vec()
            })
            .unwrap_or_default();

        card.spawn((
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::all(Val::Px(12.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                border_radius: metrics::radius(metrics::RADIUS_SM),
                ..default()
            },
            BackgroundColor(p.surface_input),
        ))
        .with_children(|log_box| {
            if log_lines.is_empty() {
                log_box.spawn((
                    Text::new("No launcher log entries recorded yet."),
                    fonts.mono_sm(),
                    TextColor(p.text_muted),
                ));
            } else {
                for line in log_lines {
                    let color = if line.contains("[ERROR]") {
                        p.error
                    } else if line.contains("[WARN]") {
                        p.warning
                    } else {
                        p.text_secondary
                    };
                    log_box.spawn((Text::new(line), fonts.mono_sm(), TextColor(color)));
                }
            }
        });
    });
}
