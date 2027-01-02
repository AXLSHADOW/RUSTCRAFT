//! Accounts screen: Native Microsoft browser OAuth2 + PKCE sign-in, account switching,
//! and Windows Credential Manager status.

use bevy::prelude::*;
use outpost_launcher_core::accounts::BrowserAuthStage;
use outpost_launcher_core::offline_profiles::{
    dev_offline_profiles_enabled, OFFLINE_MULTIPLAYER_NOTICE,
};

use crate::components::{
    spawn_button, spawn_card, spawn_error_state, spawn_input_field, spawn_loading_spinner,
    spawn_section_header, spawn_status_pill, ButtonVariant, IconKind, SemanticTone,
};
use crate::state::{FocusedInput, OutpostAction, OutpostLauncherState};
use crate::theme::{metrics, OutpostFonts};

/// Renders the official 4-square Microsoft logo using crisp geometric UI nodes.
fn spawn_microsoft_logo(parent: &mut ChildSpawnerCommands, size: f32) {
    let gap = (size * 0.1).max(1.5);
    let sq = (size - gap) * 0.5;
    parent
        .spawn(Node {
            width: Val::Px(size),
            height: Val::Px(size),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(gap),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|col| {
            col.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(gap),
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Node {
                        width: Val::Px(sq),
                        height: Val::Px(sq),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.949, 0.314, 0.133)), // #F25022
                ));
                top.spawn((
                    Node {
                        width: Val::Px(sq),
                        height: Val::Px(sq),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.498, 0.729, 0.0)), // #7FBA00
                ));
            });

            col.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(gap),
                ..default()
            })
            .with_children(|bot| {
                bot.spawn((
                    Node {
                        width: Val::Px(sq),
                        height: Val::Px(sq),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.0, 0.643, 0.937)), // #00A4EF
                ));
                bot.spawn((
                    Node {
                        width: Val::Px(sq),
                        height: Val::Px(sq),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(1.0, 0.725, 0.0)), // #FFB900
                ));
            });
        });
}

pub fn build_accounts_screen(
    parent: &mut ChildSpawnerCommands,
    state: &OutpostLauncherState,
    fonts: &OutpostFonts,
) {
    let p = crate::theme::active();
    let ms_status = state.microsoft_auth_status();
    let ms_enabled = ms_status.is_enabled();
    let offline_eligibility = state.offline_eligibility();
    let client_configured = state.resolved_ms_client_id().is_ok();
    let has_accounts = !state.accounts.accounts.is_empty();

    // Header + Add Account CTA (when Microsoft provider is enabled and already signed in)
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
                flex_basis: Val::Px(320.0),
                ..default()
            })
            .with_children(|left| {
                spawn_section_header(
                    left,
                    fonts,
                    "Accounts & Modes",
                    Some(if ms_enabled {
                        "Sign in with your default browser. Credentials are stored securely in Windows Credential Manager."
                    } else {
                        "Offline mode is currently active. Online authentication will be available in a future release."
                    }),
                );
            });

            if ms_enabled && has_accounts {
                spawn_button(
                    hdr,
                    fonts,
                    OutpostAction::StartMicrosoftSignIn,
                    if state.auth_in_progress {
                        "Signing In..."
                    } else {
                        "Sign in with Microsoft"
                    },
                    ButtonVariant::Primary,
                    Some(IconKind::Plus),
                    None,
                    state.auth_in_progress,
                    Some("Open your default browser to add another Microsoft account"),
                );
            }
        });

    // Offline Profiles Card: only interactive in explicit dev-offline-profiles builds.
    if dev_offline_profiles_enabled() {
        spawn_card(parent, false, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Text::new("Offline Profiles (Development Build)"),
                    fonts.heading_md(),
                    TextColor(p.text_main),
                ));
                spawn_status_pill(
                    top,
                    fonts,
                    &format!("{} Saved", state.offline_profiles.profiles.len()),
                    SemanticTone::Warning,
                );
            });

            card.spawn((
                Text::new(OFFLINE_MULTIPLAYER_NOTICE),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));

            spawn_input_field(
                card,
                fonts,
                FocusedInput::OfflineUsername,
                "Username (3-16 chars: letters, numbers, underscore)",
                &state.offline_username_input,
                "e.g. Builder_01",
                state.focused_input == FocusedInput::OfflineUsername,
            );

            if let Some(ref err) = state.offline_profile_error {
                card.spawn((Text::new(err), fonts.body_sm(), TextColor(p.error)));
            }

            card.spawn(Node {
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
                    OutpostAction::CreateOfflineProfile,
                    "Create Offline Profile",
                    ButtonVariant::Primary,
                    Some(IconKind::Plus),
                    None,
                    false,
                    Some("Create a local username-based profile for offline-mode servers"),
                );
            });

            for profile in &state.offline_profiles.profiles {
                let is_active = state.offline_profiles.active_profile_id == Some(profile.id);
                card.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        padding: UiRect::axes(Val::Px(12.0), Val::Px(10.0)),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        flex_wrap: FlexWrap::Wrap,
                        column_gap: Val::Px(10.0),
                        row_gap: Val::Px(8.0),
                        border: UiRect::all(Val::Px(if is_active { 1.5 } else { 1.0 })),
                        border_radius: metrics::radius(metrics::RADIUS_SM),
                        ..default()
                    },
                    BackgroundColor(if is_active {
                        p.surface_elevated
                    } else {
                        p.bg_main
                    }),
                    BorderColor::all(if is_active {
                        p.accent_primary
                    } else {
                        p.border_subtle
                    }),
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
                        .with_children(|hdr| {
                            hdr.spawn((
                                Text::new(&profile.username),
                                fonts.label(),
                                TextColor(p.text_main),
                            ));
                            spawn_status_pill(hdr, fonts, "Offline", SemanticTone::Warning);
                            if is_active {
                                spawn_status_pill(hdr, fonts, "Active", SemanticTone::Success);
                            }
                        });
                        info.spawn((
                            Text::new(format!("Offline UUID: {}", profile.uuid)),
                            fonts.mono_sm(),
                            TextColor(p.text_muted),
                        ));
                    });

                    item.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(6.0),
                        flex_wrap: FlexWrap::Wrap,
                        row_gap: Val::Px(4.0),
                        ..default()
                    })
                    .with_children(|btns| {
                        if !is_active {
                            spawn_button(
                                btns,
                                fonts,
                                OutpostAction::SelectOfflineProfile(profile.id),
                                "Use",
                                ButtonVariant::Primary,
                                Some(IconKind::Check),
                                None,
                                false,
                                Some("Select this offline profile"),
                            );
                        }
                        spawn_button(
                            btns,
                            fonts,
                            OutpostAction::RenameOfflineProfile(profile.id),
                            "Rename",
                            ButtonVariant::Secondary,
                            None,
                            None,
                            false,
                            Some("Rename using the username entered above"),
                        );
                        spawn_button(
                            btns,
                            fonts,
                            OutpostAction::RequestDeleteOfflineProfile(profile.id),
                            "Delete",
                            ButtonVariant::Danger,
                            Some(IconKind::Trash),
                            None,
                            false,
                            Some("Delete this offline profile"),
                        );
                    });
                });
            }
        });
    } else {
        // Two-mode standard release card: OFFLINE — ACTIVE
        spawn_card(parent, false, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Text::new("Offline Mode"),
                    fonts.heading_md(),
                    TextColor(p.text_main),
                ));
                spawn_status_pill(top, fonts, "ACTIVE", SemanticTone::Success);
            });
            card.spawn((
                Text::new(
                    "Manage local installations, Minecraft versions, Java runtimes, memory settings, and launcher preferences without signing in to Microsoft.",
                ),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
            card.spawn((
                Text::new(
                    "Note: Local launcher profiles are never represented as authenticated Microsoft accounts and do not provide online-mode server authentication.",
                ),
                fonts.caption(),
                TextColor(p.text_muted),
            ));
            card.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|btns| {
                spawn_button(
                    btns,
                    fonts,
                    OutpostAction::SwitchTab(crate::state::LauncherTab::Installations),
                    "Manage Installations",
                    ButtonVariant::Primary,
                    Some(IconKind::Layers),
                    None,
                    false,
                    Some("Create, duplicate, verify, or configure local installations"),
                );
            });
        });
    }

    // Two-mode card: ONLINE — COMING LATER (when Microsoft auth is disabled)
    if !ms_enabled {
        spawn_card(parent, false, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|brand| {
                    spawn_microsoft_logo(brand, 22.0);
                    brand.spawn((
                        Text::new("Online Mode"),
                        fonts.heading_md(),
                        TextColor(p.text_main),
                    ));
                });
                spawn_status_pill(top, fonts, "COMING LATER", SemanticTone::Warning);
            });
            card.spawn((
                Text::new(
                    "Microsoft OAuth 2.0 + PKCE, Xbox Live & XSTS, Minecraft Services ownership verification, profile retrieval, and Windows Credential Manager integration are preserved for a future release.",
                ),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
            card.spawn((
                Text::new(
                    "No Microsoft Client ID is required in the current release. Online mode is disabled until a future update.",
                ),
                fonts.caption(),
                TextColor(p.text_muted),
            ));
        });
        return;
    }

    // When Microsoft auth IS enabled, show Offline Launch Eligibility status card
    spawn_card(parent, false, 18.0, |card| {
        card.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            flex_wrap: FlexWrap::Wrap,
            row_gap: Val::Px(8.0),
            ..default()
        })
        .with_children(|top| {
            top.spawn((
                Text::new("Offline Launch Eligibility"),
                fonts.heading_md(),
                TextColor(p.text_main),
            ));
            spawn_status_pill(
                top,
                fonts,
                if offline_eligibility.is_eligible() {
                    "Cached Profile Verified"
                } else {
                    "Sign-In Required for Launch"
                },
                if offline_eligibility.is_eligible() {
                    SemanticTone::Success
                } else {
                    SemanticTone::Warning
                },
            );
        });
        card.spawn((
            Text::new(offline_eligibility.summary()),
            fonts.body(),
            TextColor(p.text_main),
        ));
        card.spawn((
            Text::new(offline_eligibility.guidance()),
            fonts.body_sm(),
            TextColor(p.text_secondary),
        ));
    });

    // When Microsoft authentication is intentionally disabled, show a calm preservation notice
    // and skip the sign-in button / developer Client ID setup card.
    if !ms_enabled {
        spawn_card(parent, false, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|brand| {
                    spawn_microsoft_logo(brand, 22.0);
                    brand.spawn((
                        Text::new("Microsoft Authentication Provider"),
                        fonts.heading_md(),
                        TextColor(p.text_main),
                    ));
                });
                spawn_status_pill(top, fonts, "Disabled (Offline-First)", SemanticTone::Info);
            });
            card.spawn((
                Text::new(
                    "Microsoft OAuth 2.0 + PKCE, OIDC RS256/JWKS verification, Xbox Live, XSTS, Minecraft Services, and Windows Credential Manager integration are preserved intact and disabled in the current offline-first configuration. No Microsoft Client ID is required to manage local installations or Java runtimes.",
                ),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
        });
        return;
    }

    // Developer-only one-time Microsoft Client ID setup card (never shown in official release builds)
    if !client_configured {
        if cfg!(debug_assertions) {
            spawn_card(parent, true, 18.0, |card| {
                card.spawn((
                    Text::new("Developer Setup: Microsoft App Client ID"),
                    fonts.heading_md(),
                    TextColor(p.text_main),
                ));
                card.spawn((
                    Text::new(
                        "Development build only: enter your Microsoft Entra Public Client ID (Platform: Mobile and desktop applications, Redirect URI: http://localhost, no client secret) or set OUTPOST_MS_CLIENT_ID.",
                    ),
                    fonts.body_sm(),
                    TextColor(p.text_secondary),
                ));
                spawn_input_field(
                    card,
                    fonts,
                    FocusedInput::AccountsClientId,
                    "Microsoft Application (Client) ID",
                    &state.accounts_client_id_input,
                    "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx",
                    state.focused_input == FocusedInput::AccountsClientId,
                );
                card.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(10.0),
                    ..default()
                })
                .with_children(|row| {
                    spawn_button(
                        row,
                        fonts,
                        OutpostAction::SaveMsClientId,
                        "Save Client ID",
                        ButtonVariant::Primary,
                        Some(IconKind::Check),
                        None,
                        false,
                        Some("Save Public Client ID to outpost_config.json"),
                    );
                });
            });
        } else {
            spawn_error_state(
                parent,
                fonts,
                "Microsoft Sign-In Unavailable",
                "Microsoft sign-in is temporarily unavailable in this build. Please try again later.",
            );
        }
    }

    // Error / cancellation notice with Retry action
    if let Some(ref err) = state.auth_error {
        spawn_error_state(parent, fonts, "Authentication Notice", err);
        if !state.auth_in_progress {
            parent
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(10.0),
                    ..default()
                })
                .with_children(|row| {
                    spawn_button(
                        row,
                        fonts,
                        OutpostAction::StartMicrosoftSignIn,
                        "Retry Sign-In",
                        ButtonVariant::Primary,
                        Some(IconKind::Refresh),
                        None,
                        false,
                        Some("Start a new Microsoft browser sign-in attempt"),
                    );
                });
        }
    }

    // Active Browser Sign-In Progress Card
    if state.auth_in_progress {
        let current_stage = state.auth_stage.unwrap_or(BrowserAuthStage::OpeningBrowser);

        spawn_card(parent, true, 18.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|title_row| {
                    spawn_microsoft_logo(title_row, 22.0);
                    title_row.spawn((
                        Text::new("Signing In with Microsoft"),
                        fonts.heading_md(),
                        TextColor(p.text_main),
                    ));
                });

                top.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|right| {
                    spawn_loading_spinner(right);
                    spawn_button(
                        right,
                        fonts,
                        OutpostAction::CancelMicrosoftSignIn,
                        "Cancel",
                        ButtonVariant::Secondary,
                        Some(IconKind::Close),
                        None,
                        false,
                        Some("Cancel the pending browser sign-in"),
                    );
                });
            });

            // Step-by-step progress indicators
            let stages = [
                (BrowserAuthStage::OpeningBrowser, "Opening browser"),
                (
                    BrowserAuthStage::WaitingForCallback,
                    "Waiting for Microsoft authentication",
                ),
                (
                    BrowserAuthStage::CompletingVerification,
                    "Completing account verification",
                ),
                (
                    BrowserAuthStage::RetrievingProfile,
                    "Retrieving Minecraft profile",
                ),
            ];
            let current_idx = stages
                .iter()
                .position(|(s, _)| *s == current_stage)
                .unwrap_or(0);

            card.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                padding: UiRect::top(Val::Px(6.0)),
                ..default()
            })
            .with_children(|steps_col| {
                for (idx, (_, label)) in stages.iter().enumerate() {
                    let (tone, prefix) = if idx < current_idx {
                        (SemanticTone::Success, "Done")
                    } else if idx == current_idx {
                        (SemanticTone::Accent, "Active")
                    } else {
                        (SemanticTone::Neutral, "Pending")
                    };
                    steps_col
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(10.0),
                            ..default()
                        })
                        .with_children(|row| {
                            spawn_status_pill(row, fonts, prefix, tone);
                            row.spawn((
                                Text::new(*label),
                                fonts.body_sm(),
                                TextColor(if idx == current_idx {
                                    p.text_main
                                } else {
                                    p.text_secondary
                                }),
                            ));
                        });
                }
            });

            card.spawn((
                Text::new("Complete sign-in on Microsoft's official website in your browser. You will be returned to OUTPOST automatically."),
                fonts.body_sm(),
                TextColor(p.text_muted),
            ));
        });
    }

    // Before-login card when no accounts are signed in
    if !has_accounts {
        spawn_card(parent, true, 22.0, |card| {
            card.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                row_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|top| {
                top.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(14.0),
                    ..default()
                })
                .with_children(|brand| {
                    spawn_microsoft_logo(brand, 28.0);
                    brand
                        .spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(2.0),
                            ..default()
                        })
                        .with_children(|col| {
                            col.spawn((
                                Text::new("Sign in with Microsoft"),
                                fonts.heading_md(),
                                TextColor(p.text_main),
                            ));
                            col.spawn((
                                Text::new("Account status: Not signed in"),
                                fonts.body_sm(),
                                TextColor(p.text_secondary),
                            ));
                        });
                });

                spawn_status_pill(top, fonts, "Not signed in", SemanticTone::Neutral);
            });

            card.spawn((
                Text::new("Clicking Sign in with Microsoft will open your default web browser to Microsoft's official login page. After you approve access, your browser will automatically redirect back to OUTPOST and verify your Minecraft: Java Edition profile."),
                fonts.body(),
                TextColor(p.text_secondary),
            ));

            card.spawn(Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(12.0),
                padding: UiRect::top(Val::Px(4.0)),
                ..default()
            })
            .with_children(|actions| {
                spawn_button(
                    actions,
                    fonts,
                    OutpostAction::StartMicrosoftSignIn,
                    if state.auth_in_progress {
                        "Signing In..."
                    } else {
                        "Sign in with Microsoft"
                    },
                    ButtonVariant::Primary,
                    Some(IconKind::External),
                    None,
                    state.auth_in_progress,
                    Some("Open your default browser to sign in with Microsoft"),
                );
            });
        });
    } else {
        // Saved Accounts List
        for acc in &state.accounts.accounts {
            let is_active =
                state.accounts.active_account_key.as_deref() == Some(acc.account_key.as_str());
            let initial = acc
                .username
                .chars()
                .next()
                .unwrap_or('M')
                .to_ascii_uppercase()
                .to_string();

            parent
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        padding: UiRect::all(Val::Px(16.0)),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        flex_wrap: FlexWrap::Wrap,
                        column_gap: Val::Px(14.0),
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
                        p.accent_primary
                    } else {
                        p.border_subtle
                    }),
                ))
                .with_children(|card| {
                    // Left: Avatar badge + identity
                    card.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(14.0),
                        ..default()
                    })
                    .with_children(|left| {
                        left.spawn((
                            Node {
                                width: Val::Px(44.0),
                                height: Val::Px(44.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                border_radius: metrics::radius(metrics::RADIUS_SM),
                                border: UiRect::all(Val::Px(1.0)),
                                ..default()
                            },
                            BackgroundColor(if is_active {
                                p.accent_subtle_bg
                            } else {
                                p.bg_main
                            }),
                            BorderColor::all(if is_active {
                                p.accent_primary
                            } else {
                                p.border_subtle
                            }),
                        ))
                        .with_children(|av| {
                            av.spawn((
                                Text::new(initial),
                                fonts.heading_lg(),
                                TextColor(if is_active {
                                    p.accent_primary
                                } else {
                                    p.text_main
                                }),
                            ));
                        });

                        left.spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(3.0),
                            ..default()
                        })
                        .with_children(|info| {
                            info.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|name_row| {
                                name_row.spawn((
                                    Text::new(&acc.username),
                                    fonts.heading_md(),
                                    TextColor(p.text_main),
                                ));
                                if is_active {
                                    spawn_status_pill(
                                        name_row,
                                        fonts,
                                        "Active",
                                        SemanticTone::Accent,
                                    );
                                }
                                spawn_status_pill(
                                    name_row,
                                    fonts,
                                    if acc.owns_java_edition {
                                        "Verified Account"
                                    } else {
                                        "No License"
                                    },
                                    if acc.owns_java_edition {
                                        SemanticTone::Success
                                    } else {
                                        SemanticTone::Error
                                    },
                                );
                            });

                            info.spawn((
                                Text::new(format!("UUID: {}", acc.uuid)),
                                fonts.mono_sm(),
                                TextColor(p.text_muted),
                            ));
                        });
                    });

                    // Right: Switch / Sign Out
                    card.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(8.0),
                        ..default()
                    })
                    .with_children(|actions| {
                        if !is_active {
                            spawn_button(
                                actions,
                                fonts,
                                OutpostAction::SwitchAccount(acc.account_key.clone()),
                                "Set Active",
                                ButtonVariant::Secondary,
                                Some(IconKind::Check),
                                None,
                                false,
                                None,
                            );
                        }
                        spawn_button(
                            actions,
                            fonts,
                            OutpostAction::RequestRemoveAccount(acc.account_key.clone()),
                            "Sign Out",
                            ButtonVariant::Danger,
                            Some(IconKind::Trash),
                            None,
                            false,
                            Some("Sign out and clear Windows Credential Manager tokens"),
                        );
                    });
                });
        }
    }
}
