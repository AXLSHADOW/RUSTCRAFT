//! Reusable OUTPOST Launcher UI component library.

use bevy::prelude::*;

use crate::focus::{FocusScope, Focusable};
use crate::state::{FocusedInput, OutpostAction, TooltipText};
use crate::theme::{metrics, OutpostFonts};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticTone {
    Accent,
    Success,
    Warning,
    Error,
    Info,
    Neutral,
}

impl SemanticTone {
    pub fn fg(self) -> Color {
        let p = crate::theme::active();
        match self {
            Self::Accent => p.accent_primary,
            Self::Success => p.success,
            Self::Warning => p.warning,
            Self::Error => p.error,
            Self::Info => p.info,
            Self::Neutral => p.text_secondary,
        }
    }

    pub fn bg(self) -> Color {
        let p = crate::theme::active();
        match self {
            Self::Accent => p.accent_subtle_bg,
            Self::Success => p.success_bg,
            Self::Warning => p.warning_bg,
            Self::Error => p.error_bg,
            Self::Info => p.info_bg,
            Self::Neutral => p.surface_elevated,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

#[derive(Component, Clone, Copy)]
pub struct StyledButton {
    pub variant: ButtonVariant,
    pub disabled: bool,
}

#[derive(Component, Clone, Copy)]
pub struct ThemePreviewCard {
    pub selected: bool,
    pub accent_primary: Color,
    pub accent_hover: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub surface_primary: Color,
    pub surface_elevated: Color,
}

#[derive(Component)]
pub struct AnimatedSpinnerDot {
    pub phase_offset: f32,
}

#[derive(Component)]
pub struct ProgressLabelText;

#[derive(Component)]
pub struct ProgressPercentText;

#[derive(Component)]
pub struct ProgressBarFill;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Play,
    Stop,
    User,
    Layers,
    Sliders,
    Terminal,
    Info,
    Plus,
    Trash,
    Refresh,
    Check,
    Alert,
    Copy,
    Folder,
    Search,
    Menu,
    Minimize,
    Maximize,
    Restore,
    Close,
    External,
}

/// Spawns a crisp geometric vector-style icon using Bevy UI nodes (never relies on Unicode font glyphs).
pub fn spawn_icon(parent: &mut ChildSpawnerCommands, kind: IconKind, color: Color, size: f32) {
    parent
        .spawn(Node {
            width: Val::Px(size),
            height: Val::Px(size),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|box_node| match kind {
            IconKind::Play => {
                // Stylized emerald play badge (2-bar + diamond step)
                box_node
                    .spawn(Node {
                        width: Val::Px(size * 0.72),
                        height: Val::Px(size * 0.72),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        column_gap: Val::Px(1.5),
                        ..default()
                    })
                    .with_children(|g| {
                        g.spawn((
                            Node {
                                width: Val::Px((size * 0.18).max(2.0)),
                                height: Val::Px(size * 0.68),
                                border_radius: metrics::radius(1.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        g.spawn((
                            Node {
                                width: Val::Px((size * 0.18).max(2.0)),
                                height: Val::Px(size * 0.44),
                                border_radius: metrics::radius(1.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        g.spawn((
                            Node {
                                width: Val::Px((size * 0.16).max(2.0)),
                                height: Val::Px(size * 0.22),
                                border_radius: metrics::radius(1.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    });
            }
            IconKind::Stop => {
                box_node.spawn((
                    Node {
                        width: Val::Px(size * 0.58),
                        height: Val::Px(size * 0.58),
                        border_radius: metrics::radius(2.5),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            }
            IconKind::User => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(2.0),
                        ..default()
                    })
                    .with_children(|u| {
                        u.spawn((
                            Node {
                                width: Val::Px(size * 0.36),
                                height: Val::Px(size * 0.36),
                                border_radius: metrics::radius(99.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        u.spawn((
                            Node {
                                width: Val::Px(size * 0.66),
                                height: Val::Px(size * 0.28),
                                border_radius: BorderRadius::top(Val::Px(size * 0.2)),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    });
            }
            IconKind::Layers => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(2.5),
                        ..default()
                    })
                    .with_children(|l| {
                        for w in [0.70, 0.70, 0.70] {
                            l.spawn((
                                Node {
                                    width: Val::Px(size * w),
                                    height: Val::Px((size * 0.14).max(2.0)),
                                    border_radius: metrics::radius(1.5),
                                    ..default()
                                },
                                BackgroundColor(color),
                            ));
                        }
                    });
            }
            IconKind::Sliders => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        width: Val::Px(size * 0.72),
                        height: Val::Px(size * 0.62),
                        ..default()
                    })
                    .with_children(|s| {
                        for offset in [0.2, 0.65] {
                            s.spawn(Node {
                                width: Val::Percent(100.0),
                                height: Val::Px(size * 0.22),
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|row| {
                                row.spawn((
                                    Node {
                                        width: Val::Percent(100.0),
                                        height: Val::Px(2.0),
                                        ..default()
                                    },
                                    BackgroundColor(color.with_alpha(0.55)),
                                ));
                                row.spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Percent(offset * 70.0),
                                        width: Val::Px(5.0),
                                        height: Val::Px(5.0),
                                        border_radius: metrics::radius(99.0),
                                        ..default()
                                    },
                                    BackgroundColor(color),
                                ));
                            });
                        }
                    });
            }
            IconKind::Terminal => {
                box_node
                    .spawn((
                        Node {
                            width: Val::Px(size * 0.78),
                            height: Val::Px(size * 0.66),
                            border: UiRect::all(Val::Px(1.5)),
                            border_radius: metrics::radius(3.0),
                            padding: UiRect::all(Val::Px(2.5)),
                            align_items: AlignItems::FlexEnd,
                            ..default()
                        },
                        BorderColor::all(color),
                    ))
                    .with_children(|t| {
                        t.spawn((
                            Node {
                                width: Val::Px(size * 0.30),
                                height: Val::Px(2.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    });
            }
            IconKind::Info => {
                box_node
                    .spawn((
                        Node {
                            width: Val::Px(size * 0.76),
                            height: Val::Px(size * 0.76),
                            border: UiRect::all(Val::Px(1.5)),
                            border_radius: metrics::radius(99.0),
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(1.5),
                            ..default()
                        },
                        BorderColor::all(color),
                    ))
                    .with_children(|i| {
                        i.spawn((
                            Node {
                                width: Val::Px(2.0),
                                height: Val::Px(2.0),
                                border_radius: metrics::radius(99.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        i.spawn((
                            Node {
                                width: Val::Px(2.0),
                                height: Val::Px(size * 0.24),
                                border_radius: metrics::radius(1.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    });
            }
            IconKind::Plus => {
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Px(size * 0.65),
                        height: Val::Px(2.0),
                        border_radius: metrics::radius(1.0),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Px(2.0),
                        height: Val::Px(size * 0.65),
                        border_radius: metrics::radius(1.0),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            }
            IconKind::Trash => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: Val::Px(1.5),
                        ..default()
                    })
                    .with_children(|t| {
                        t.spawn((
                            Node {
                                width: Val::Px(size * 0.68),
                                height: Val::Px(2.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        t.spawn((
                            Node {
                                width: Val::Px(size * 0.50),
                                height: Val::Px(size * 0.48),
                                border: UiRect::all(Val::Px(1.5)),
                                border_radius: BorderRadius::bottom(Val::Px(2.5)),
                                ..default()
                            },
                            BorderColor::all(color),
                        ));
                    });
            }
            IconKind::Refresh => {
                // Circular reload ring with an open gap and crisp arrow head dot.
                box_node.spawn((
                    Node {
                        width: Val::Px(size * 0.66),
                        height: Val::Px(size * 0.66),
                        border: UiRect::all(Val::Px(1.8)),
                        border_radius: metrics::radius(99.0),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
                // Small top-right arrow notch in surface color to open the arc, plus arrowhead
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(size * 0.14),
                        top: Val::Px(size * 0.22),
                        width: Val::Px(size * 0.22),
                        height: Val::Px(size * 0.20),
                        ..default()
                    },
                    BackgroundColor(crate::theme::active().surface_elevated),
                ));
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(size * 0.12),
                        top: Val::Px(size * 0.14),
                        width: Val::Px(size * 0.22),
                        height: Val::Px(2.0),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(size * 0.12),
                        top: Val::Px(size * 0.14),
                        width: Val::Px(2.0),
                        height: Val::Px(size * 0.22),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            }
            IconKind::Check => {
                // Crisp geometric checkmark drawn with positioned segments (no rotation artifacts).
                let px = (size * 0.15).max(1.8);
                for (tx, ty) in [
                    (0.20, 0.52),
                    (0.28, 0.60),
                    (0.36, 0.68),
                    (0.45, 0.60),
                    (0.54, 0.50),
                    (0.63, 0.40),
                    (0.72, 0.30),
                ] {
                    box_node.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(size * tx - px * 0.5),
                            top: Val::Px(size * ty - px * 0.5),
                            width: Val::Px(px),
                            height: Val::Px(px),
                            ..default()
                        },
                        BackgroundColor(color),
                    ));
                }
            }
            IconKind::Alert => {
                box_node
                    .spawn((
                        Node {
                            width: Val::Px(size * 0.74),
                            height: Val::Px(size * 0.74),
                            border: UiRect::all(Val::Px(1.6)),
                            border_radius: metrics::radius(4.0),
                            flex_direction: FlexDirection::Column,
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(1.5),
                            ..default()
                        },
                        BorderColor::all(color),
                    ))
                    .with_children(|a| {
                        a.spawn((
                            Node {
                                width: Val::Px(2.0),
                                height: Val::Px(size * 0.26),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        a.spawn((
                            Node {
                                width: Val::Px(2.0),
                                height: Val::Px(2.0),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    });
            }
            IconKind::Copy => {
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(size * 0.16),
                        top: Val::Px(size * 0.16),
                        width: Val::Px(size * 0.48),
                        height: Val::Px(size * 0.54),
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: metrics::radius(2.0),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(size * 0.14),
                        bottom: Val::Px(size * 0.14),
                        width: Val::Px(size * 0.48),
                        height: Val::Px(size * 0.54),
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: metrics::radius(2.0),
                        ..default()
                    },
                    BackgroundColor(crate::theme::active().surface_elevated),
                    BorderColor::all(color),
                ));
            }
            IconKind::Folder => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::FlexStart,
                        ..default()
                    })
                    .with_children(|f| {
                        f.spawn((
                            Node {
                                width: Val::Px(size * 0.34),
                                height: Val::Px(3.0),
                                border_radius: BorderRadius::top(Val::Px(2.0)),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                        f.spawn((
                            Node {
                                width: Val::Px(size * 0.72),
                                height: Val::Px(size * 0.48),
                                border: UiRect::all(Val::Px(1.5)),
                                border_radius: metrics::radius(2.5),
                                ..default()
                            },
                            BorderColor::all(color),
                        ));
                    });
            }
            IconKind::Search => {
                // Magnifying glass lens + crisp diagonal handle.
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(size * 0.12),
                        top: Val::Px(size * 0.10),
                        width: Val::Px(size * 0.52),
                        height: Val::Px(size * 0.52),
                        border: UiRect::all(Val::Px(1.6)),
                        border_radius: metrics::radius(99.0),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
                let px = (size * 0.14).max(1.6);
                for step in 0..4 {
                    let t = step as f32 / 3.0;
                    box_node.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(size * (0.56 + t * 0.24) - px * 0.5),
                            top: Val::Px(size * (0.56 + t * 0.24) - px * 0.5),
                            width: Val::Px(px),
                            height: Val::Px(px),
                            ..default()
                        },
                        BackgroundColor(color),
                    ));
                }
            }
            IconKind::Menu => {
                box_node
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        width: Val::Px(size * 0.72),
                        height: Val::Px(size * 0.52),
                        ..default()
                    })
                    .with_children(|m| {
                        for _ in 0..3 {
                            m.spawn((
                                Node {
                                    width: Val::Percent(100.0),
                                    height: Val::Px(2.0),
                                    border_radius: metrics::radius(1.0),
                                    ..default()
                                },
                                BackgroundColor(color),
                            ));
                        }
                    });
            }
            IconKind::Minimize => {
                box_node.spawn((
                    Node {
                        width: Val::Px(size * 0.72),
                        height: Val::Px(1.5),
                        margin: UiRect::top(Val::Px(size * 0.25)),
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            }
            IconKind::Maximize => {
                box_node.spawn((
                    Node {
                        width: Val::Px(size * 0.68),
                        height: Val::Px(size * 0.68),
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: metrics::radius(1.5),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
            }
            IconKind::Restore => {
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(size * 0.10),
                        top: Val::Px(size * 0.10),
                        width: Val::Px(size * 0.54),
                        height: Val::Px(size * 0.54),
                        border: UiRect::all(Val::Px(1.4)),
                        border_radius: metrics::radius(1.0),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
                box_node.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(size * 0.10),
                        bottom: Val::Px(size * 0.10),
                        width: Val::Px(size * 0.54),
                        height: Val::Px(size * 0.54),
                        border: UiRect::all(Val::Px(1.4)),
                        border_radius: metrics::radius(1.0),
                        ..default()
                    },
                    BackgroundColor(crate::theme::active().bg_titlebar),
                    BorderColor::all(color),
                ));
            }
            IconKind::Close => {
                // Crisp solid diagonal X drawn with positioned segments (works reliably without UI rotation bugs).
                let px = (size * 0.16).max(1.8);
                let steps = 9;
                let span = size * 0.62;
                let start = (size - span) * 0.5;
                for i in 0..steps {
                    let t = i as f32 / (steps - 1) as f32;
                    let x = start + t * span - px * 0.5;
                    let y1 = start + t * span - px * 0.5;
                    let y2 = start + (1.0 - t) * span - px * 0.5;
                    box_node.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(x),
                            top: Val::Px(y1),
                            width: Val::Px(px),
                            height: Val::Px(px),
                            ..default()
                        },
                        BackgroundColor(color),
                    ));
                    if (y2 - y1).abs() > 0.2 {
                        box_node.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(x),
                                top: Val::Px(y2),
                                width: Val::Px(px),
                                height: Val::Px(px),
                                ..default()
                            },
                            BackgroundColor(color),
                        ));
                    }
                }
            }
            IconKind::External => {
                box_node.spawn((
                    Node {
                        width: Val::Px(size * 0.60),
                        height: Val::Px(size * 0.60),
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: metrics::radius(2.5),
                        ..default()
                    },
                    BorderColor::all(color),
                ));
            }
        });
}

pub fn spawn_button(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    action: OutpostAction,
    label: &str,
    variant: ButtonVariant,
    icon: Option<IconKind>,
    width: Option<f32>,
    disabled: bool,
    tooltip: Option<&str>,
) {
    spawn_button_in(
        parent,
        fonts,
        action,
        label,
        variant,
        icon,
        width,
        disabled,
        tooltip,
        FocusScope::Main,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_button_in(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    action: OutpostAction,
    label: &str,
    variant: ButtonVariant,
    icon: Option<IconKind>,
    width: Option<f32>,
    disabled: bool,
    tooltip: Option<&str>,
    scope: FocusScope,
) {
    let p = crate::theme::active();
    let (bg, border, text_color) = match (variant, disabled) {
        (_, true) => (p.surface_primary, p.border_subtle, p.text_muted),
        (ButtonVariant::Primary, false) => (p.accent_primary, p.accent_hover, p.accent_text_dark),
        (ButtonVariant::Secondary, false) => (p.surface_elevated, p.border_subtle, p.text_main),
        (ButtonVariant::Danger, false) => (p.error_bg, p.error.with_alpha(0.55), p.error),
        (ButtonVariant::Ghost, false) => (Color::NONE, Color::NONE, p.text_secondary),
    };

    let mut entity = parent.spawn((
        Interaction::default(),
        Focusable::button_in(scope, disabled),
        StyledButton { variant, disabled },
        action,
        Node {
            width: width.map(Val::Px).unwrap_or(Val::Auto),
            height: Val::Px(metrics::BTN_HEIGHT_MD),
            padding: UiRect::horizontal(Val::Px(14.0)),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            column_gap: Val::Px(8.0),
            border: UiRect::all(Val::Px(if variant == ButtonVariant::Ghost {
                0.0
            } else {
                1.0
            })),
            border_radius: metrics::radius(metrics::RADIUS_SM),
            ..default()
        },
        BackgroundColor(bg),
        BorderColor::all(border),
    ));

    if let Some(tip) = tooltip {
        entity.insert(TooltipText(tip.to_owned()));
    }

    entity.with_children(|btn| {
        if let Some(ic) = icon {
            spawn_icon(btn, ic, text_color, 14.0);
        }
        btn.spawn((Text::new(label), fonts.label(), TextColor(text_color)));
    });
}

pub fn spawn_section_header(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    title: &str,
    subtitle: Option<&str>,
) {
    let p = crate::theme::active();
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(3.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(10.0)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_MD),
                ..default()
            },
            BackgroundColor(p.bg_titlebar.with_alpha(0.62)),
            BorderColor::all(p.border_subtle),
        ))
        .with_children(|hdr| {
            hdr.spawn((Text::new(title), fonts.heading_lg(), TextColor(p.text_main)));
            if let Some(sub) = subtitle {
                hdr.spawn((Text::new(sub), fonts.body_sm(), TextColor(p.text_secondary)));
            }
        });
}

pub fn spawn_status_pill(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    label: &str,
    tone: SemanticTone,
) {
    parent
        .spawn((
            Node {
                padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_PILL),
                ..default()
            },
            BackgroundColor(tone.bg()),
            BorderColor::all(tone.fg().with_alpha(0.45)),
        ))
        .with_children(|pill| {
            pill.spawn((
                Node {
                    width: Val::Px(7.0),
                    height: Val::Px(7.0),
                    border_radius: metrics::radius(99.0),
                    ..default()
                },
                BackgroundColor(tone.fg()),
            ));
            pill.spawn((Text::new(label), fonts.caption(), TextColor(tone.fg())));
        });
}

pub fn spawn_card(
    parent: &mut ChildSpawnerCommands,
    elevated: bool,
    padding_px: f32,
    build: impl FnOnce(&mut ChildSpawnerCommands),
) {
    let p = crate::theme::active();
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(padding_px)),
                row_gap: Val::Px(10.0),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_MD),
                ..default()
            },
            BackgroundColor(if elevated {
                p.surface_elevated
            } else {
                p.surface_primary
            }),
            BorderColor::all(if elevated {
                p.border_strong
            } else {
                p.border_subtle
            }),
        ))
        .with_children(build);
}

pub fn spawn_input_field(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    field: FocusedInput,
    label: &str,
    value: &str,
    placeholder: &str,
    is_focused: bool,
) {
    let p = crate::theme::active();
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(5.0),
            ..default()
        })
        .with_children(|col| {
            if !label.is_empty() {
                col.spawn((
                    Text::new(label),
                    fonts.caption(),
                    TextColor(p.text_secondary),
                ));
            }
            let input_scope = if field == FocusedInput::ModalInstallName {
                FocusScope::CreateModal
            } else {
                FocusScope::Main
            };
            col.spawn((
                Interaction::default(),
                Focusable::text_input(input_scope),
                OutpostAction::FocusInput(field),
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(38.0),
                    padding: UiRect::horizontal(Val::Px(12.0)),
                    align_items: AlignItems::Center,
                    border: UiRect::all(Val::Px(if is_focused { 1.5 } else { 1.0 })),
                    border_radius: metrics::radius(metrics::RADIUS_SM),
                    ..default()
                },
                BackgroundColor(p.surface_input),
                BorderColor::all(if is_focused {
                    p.accent_primary
                } else {
                    p.border_subtle
                }),
            ))
            .with_children(|inp| {
                let (display, color) = if value.is_empty() {
                    if is_focused {
                        ("|".to_owned(), p.text_main)
                    } else {
                        (placeholder.to_owned(), p.text_muted)
                    }
                } else if is_focused {
                    (format!("{value}|"), p.text_main)
                } else {
                    (value.to_owned(), p.text_main)
                };
                inp.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|inner| {
                    if field == FocusedInput::VersionSearch {
                        spawn_icon(inner, IconKind::Search, p.text_muted, 13.0);
                    }
                    inner.spawn((Text::new(display), fonts.body(), TextColor(color)));
                });
            });
        });
}

pub fn spawn_toggle_switch(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    action: OutpostAction,
    title: &str,
    description: &str,
    enabled: bool,
) {
    let p = crate::theme::active();
    parent
        .spawn((Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            padding: UiRect::vertical(Val::Px(6.0)),
            column_gap: Val::Px(16.0),
            ..default()
        },))
        .with_children(|row| {
            row.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                flex_shrink: 1.0,
                ..default()
            })
            .with_children(|txt| {
                txt.spawn((Text::new(title), fonts.label(), TextColor(p.text_main)));
                txt.spawn((
                    Text::new(description),
                    fonts.body_sm(),
                    TextColor(p.text_muted),
                ));
            });

            row.spawn((
                Interaction::default(),
                Focusable::toggle(),
                action,
                Node {
                    width: Val::Px(46.0),
                    height: Val::Px(24.0),
                    padding: UiRect::all(Val::Px(3.0)),
                    justify_content: if enabled {
                        JustifyContent::FlexEnd
                    } else {
                        JustifyContent::FlexStart
                    },
                    align_items: AlignItems::Center,
                    border: UiRect::all(Val::Px(1.0)),
                    border_radius: metrics::radius(metrics::RADIUS_PILL),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(if enabled {
                    p.accent_primary
                } else {
                    p.surface_elevated
                }),
                BorderColor::all(if enabled {
                    p.accent_hover
                } else {
                    p.border_strong
                }),
            ))
            .with_children(|track| {
                track.spawn((
                    Node {
                        width: Val::Px(16.0),
                        height: Val::Px(16.0),
                        border_radius: metrics::radius(99.0),
                        ..default()
                    },
                    BackgroundColor(if enabled {
                        p.accent_text_dark
                    } else {
                        p.text_secondary
                    }),
                ));
            });
        });
}

pub fn spawn_progress_bar(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    label: &str,
    fraction: f32,
    tone: SemanticTone,
) {
    let clamped = fraction.clamp(0.0, 1.0);
    parent
        .spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(6.0),
            ..default()
        })
        .with_children(|col| {
            col.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|hdr| {
                hdr.spawn((
                    ProgressLabelText,
                    Text::new(label),
                    fonts.body_sm(),
                    TextColor(crate::theme::active().text_secondary),
                ));
                hdr.spawn((
                    ProgressPercentText,
                    Text::new(format!("{:.0}%", clamped * 100.0)),
                    fonts.label(),
                    TextColor(tone.fg()),
                ));
            });

            col.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(8.0),
                    border_radius: metrics::radius(metrics::RADIUS_PILL),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(crate::theme::active().surface_input),
            ))
            .with_children(|track| {
                track.spawn((
                    ProgressBarFill,
                    Node {
                        width: Val::Percent(clamped * 100.0),
                        height: Val::Percent(100.0),
                        border_radius: metrics::radius(metrics::RADIUS_PILL),
                        ..default()
                    },
                    BackgroundColor(tone.fg()),
                ));
            });
        });
}

pub fn spawn_loading_spinner(parent: &mut ChildSpawnerCommands) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: Val::Px(5.0),
            ..default()
        })
        .with_children(|row| {
            for idx in 0..3 {
                row.spawn((
                    AnimatedSpinnerDot {
                        phase_offset: idx as f32 * 0.9,
                    },
                    Node {
                        width: Val::Px(7.0),
                        height: Val::Px(7.0),
                        border_radius: metrics::radius(99.0),
                        ..default()
                    },
                    BackgroundColor(crate::theme::active().accent_primary),
                ));
            }
        });
}

#[allow(dead_code)]
pub fn spawn_empty_state(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    icon: IconKind,
    title: &str,
    description: &str,
) {
    spawn_card(parent, false, 20.0, |card| {
        card.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            row_gap: Val::Px(8.0),
            padding: UiRect::vertical(Val::Px(10.0)),
            ..default()
        })
        .with_children(|center| {
            let p = crate::theme::active();
            spawn_icon(center, icon, p.text_muted, 28.0);
            center.spawn((Text::new(title), fonts.heading_md(), TextColor(p.text_main)));
            center.spawn((
                Text::new(description),
                fonts.body_sm(),
                TextColor(p.text_secondary),
            ));
        });
    });
}

pub fn spawn_error_state(
    parent: &mut ChildSpawnerCommands,
    fonts: &OutpostFonts,
    title: &str,
    message: &str,
) {
    let p = crate::theme::active();
    parent
        .spawn((
            Node {
                width: Val::Percent(100.0),
                padding: UiRect::all(Val::Px(14.0)),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: Val::Px(12.0),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: metrics::radius(metrics::RADIUS_MD),
                ..default()
            },
            BackgroundColor(p.error_bg),
            BorderColor::all(p.error.with_alpha(0.55)),
        ))
        .with_children(|err| {
            spawn_icon(err, IconKind::Alert, p.error, 20.0);
            err.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                flex_shrink: 1.0,
                ..default()
            })
            .with_children(|txt| {
                txt.spawn((Text::new(title), fonts.label(), TextColor(p.error)));
                txt.spawn((Text::new(message), fonts.body_sm(), TextColor(p.text_main)));
            });
        });
}
