//! About OUTPOST & Verified Changelog screens.

use bevy::prelude::*;
use outpost_launcher_core::{OUTPOST_DISCLAIMER, OUTPOST_PRODUCT_NAME};
use outpost_shared::OUTPOST_VERSION;

use crate::components::{spawn_card, spawn_section_header, spawn_status_pill, SemanticTone};
use crate::state::OutpostLauncherState;
use crate::theme::{metrics, OutpostFonts};

pub fn build_about_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    spawn_section_header(
        parent,
        fonts,
        "About OUTPOST",
        Some("Independent native Rust desktop launcher for Minecraft."),
    );

    spawn_card(parent, false, 22.0, |card| {
        card.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(18.0),
            flex_wrap: FlexWrap::Wrap,
            row_gap: Val::Px(12.0),
            ..default()
        })
        .with_children(|hdr| {
            if let Some(ref logo) = state.logo_handle {
                hdr.spawn((
                    Node {
                        width: Val::Px(76.0),
                        height: Val::Px(76.0),
                        border_radius: metrics::radius(metrics::RADIUS_PILL),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    ImageNode::new(logo.clone()),
                ));
            }
            hdr.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|meta| {
                meta.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(10.0),
                    ..default()
                })
                .with_children(|title_row| {
                    title_row.spawn((
                        Text::new(OUTPOST_PRODUCT_NAME),
                        fonts.heading_xl(),
                        TextColor(p.text_main),
                    ));
                    spawn_status_pill(
                        title_row,
                        fonts,
                        &format!("v{OUTPOST_VERSION}"),
                        SemanticTone::Accent,
                    );
                });
                meta.spawn((
                    Text::new("Native Rust Desktop Launcher for Minecraft"),
                    fonts.body(),
                    TextColor(p.text_secondary),
                ));
            });
        });

        card.spawn((
            Text::new(
                "OUTPOST Launcher is an independent desktop launcher built in Rust. It fetches the \
                 complete official Mojang version catalogue, downloads and verifies client JARs, \
                 libraries, and assets using SHA-1 checksums, manages version-specific Java runtimes \
                 (including automatic Eclipse Temurin JRE downloads), and authenticates via Microsoft \
                 OAuth 2.0 Authorization Code Flow + PKCE in your default system browser.",
            ),
            fonts.body(),
            TextColor(p.text_secondary),
        ));
    });

    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Implemented Features"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));
        card.spawn((
            Text::new(
                "• Microsoft Browser Authentication: OAuth 2.0 + PKCE (S256) + OIDC nonce + loopback callback\n\
                 • Minecraft Ownership Verification: Xbox Live -> XSTS -> Minecraft Services -> Entitlement -> Profile\n\
                 • Automatic Java Management: System scan + Eclipse Temurin JRE download with SHA-256 verification\n\
                 • Complete Version Catalogue: Official Mojang Releases, Snapshots, Old Beta, and Old Alpha\n\
                 • Installation & File Verification: Atomic writes, SHA-1 checks, and safe per-version cleanup\n\
                 • Diagnostics & Crash Analysis: Redacted logs, crash-report parsing, and structured report export",
            ),
            fonts.body_sm(),
            TextColor(p.text_secondary),
        ));
    });

    spawn_card(parent, false, 18.0, |card| {
        card.spawn((
            Text::new("Security, Privacy & Dependencies"),
            fonts.heading_md(),
            TextColor(p.text_main),
        ));
        card.spawn((
            Text::new(
                "• Tokens are stored exclusively in Windows Credential Manager (never in plaintext config files)\n\
                 • No client secrets are embedded in the desktop executable\n\
                 • Diagnostic logs and exported reports automatically redact OAuth tokens, codes, and secrets\n\
                 • Built with Rust, Bevy, Tokio, Reqwest (rustls TLS), Sha1/Sha2, Serde, and Windows-Sys",
            ),
            fonts.body_sm(),
            TextColor(p.text_secondary),
        ));
    });

    spawn_card(parent, true, 18.0, |card| {
        card.spawn((
            Text::new("Legal & Third-Party Notice"),
            fonts.heading_md(),
            TextColor(p.warning),
        ));
        card.spawn((
            Text::new(OUTPOST_DISCLAIMER),
            fonts.body(),
            TextColor(p.text_main),
        ));
        card.spawn((
            Text::new(
                "Minecraft is a trademark of Mojang Synergies AB. Microsoft, Xbox, and Windows are \
                 trademarks of Microsoft Corporation. OUTPOST is not affiliated with, endorsed by, \
                 or developed by Mojang Studios, Microsoft, or Xbox.",
            ),
            fonts.caption(),
            TextColor(p.text_muted),
        ));
    });
}

/// Authoritative launcher-only changelog entries synchronized with `OUTPOST_VERSION`.
/// Contains user-facing launcher notes only (no internal commit hashes or unrelated work).
pub const LAUNCHER_CHANGELOG: &[(&str, &str, &str, &str)] = &[(
    OUTPOST_VERSION,
    "Current Release",
    "OUTPOST Launcher — Core Experience, Focus System & Polish",
    "Added:\n\
     • Centralized keyboard focus manager (Tab, Shift+Tab, arrow keys, Enter/Space activation, Escape dismissal, modal trapping & focus restoration)\n\
     • Installation profile duplication alongside create, select, verify, and safe delete workflows\n\
     • Clipboard paste (Ctrl+V) support in text inputs with control-character sanitization\n\
     • Four glassmorphic themes: Obsidian, Arctic, Midnight, and Evergreen with full scenic artwork\n\
     Improved:\n\
     • Refined Home screen layout with 72px installation card artwork banners\n\
     • Frosted section headers across secondary screens for crisp readability over bright skies\n\
     • Consistent geometric icons (Search, Check, Refresh) and concise action button labels\n\
     • DPI-safe scroll-into-view calculations and hover/pressed feedback across controls\n\
     Fixed:\n\
     • Duplicate-action focus restoration, key-repeat guards, and background input isolation in dialogs\n\
     • Stale focus ring when clicking directly into text inputs\n\
     Security:\n\
     • Standard release builds keep Microsoft OAuth 2.0 + PKCE and ownership verification enforced\n\
     • Username-only offline profiles remain gated behind explicit dev-only build boundaries",
)];

pub fn build_changelog_screen(parent: &mut ChildSpawnerCommands, fonts: &OutpostFonts) {
    let p = crate::theme::active();
    spawn_section_header(
        parent,
        fonts,
        "Changelog",
        Some(&format!(
            "User-facing release notes for OUTPOST Launcher (v{OUTPOST_VERSION})."
        )),
    );

    for (ver, status, title, details) in LAUNCHER_CHANGELOG {
        spawn_card(parent, false, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Text::new(format!("v{ver} — {title}")),
                    fonts.heading_md(),
                    TextColor(p.text_main),
                ));
                spawn_status_pill(top, fonts, status, SemanticTone::Accent);
            });
            card.spawn((
                Text::new(*details),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changelog_matches_authoritative_outpost_version() {
        assert!(
            !LAUNCHER_CHANGELOG.is_empty(),
            "changelog must contain at least the current release"
        );
        assert_eq!(
            LAUNCHER_CHANGELOG[0].0, OUTPOST_VERSION,
            "top changelog entry must stay synchronized with Cargo/OUTPOST_VERSION"
        );
    }

    #[test]
    fn changelog_contains_no_internal_commit_hashes_or_unrelated_notes() {
        for (ver, _, title, details) in LAUNCHER_CHANGELOG {
            assert!(!ver.trim().is_empty());
            assert!(!title.contains("Protocol 779"));
            assert!(!details.contains("Cargo.lock"));
            assert!(!details.contains(".gitignore"));
            assert!(!details.contains("Dedicated Server"));
        }
    }
}
