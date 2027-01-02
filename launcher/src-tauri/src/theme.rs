//! Centralized OUTPOST Launcher design system tokens, layered glass surfaces,
//! typography, radii, and four complete visual themes:
//! Obsidian (default dark), Arctic (light glass), Midnight (deep navy), and Evergreen (forest).

use bevy::prelude::*;
use bevy::text::FontSource;
use std::path::Path;
use std::sync::RwLock;

/// Scoped build-pass palette cache used by helper builders in `components.rs` and `screens/*.rs`
/// so we do not need to thread `&ThemePalette` through ~180 widget call sites.
///
/// The authoritative runtime theme state lives in the Bevy `ActiveTheme` resource (kept in sync
/// with `ClearColor` and `state.config.theme_preset` at startup, on every theme change, on reset,
/// and before each UI rebuild). Lock poisoning recovers the inner value rather than silently
/// falling back to the default theme.
static ACTIVE_PALETTE: RwLock<Option<ThemePalette>> = RwLock::new(None);

/// Authoritative Bevy ECS resource representing the currently active launcher theme.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct ActiveTheme {
    pub preset: ThemePreset,
    pub palette: ThemePalette,
}

impl ActiveTheme {
    pub fn new(preset: ThemePreset) -> Self {
        Self {
            preset,
            palette: preset.palette(),
        }
    }

    pub fn set(&mut self, preset: ThemePreset) {
        self.preset = preset;
        self.palette = preset.palette();
    }
}

/// Updates the active UI color palette cache (called at startup, on theme switch, and on rebuild).
pub fn set_active_theme(preset: ThemePreset) {
    let mut guard = ACTIVE_PALETTE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(preset.palette());
}

/// Returns the currently active `ThemePalette`, defaulting to `Obsidian` only before startup init.
pub fn active() -> ThemePalette {
    let guard = ACTIVE_PALETTE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.unwrap_or_else(|| ThemePreset::Obsidian.palette())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreset {
    #[default]
    Obsidian,
    Arctic,
    Midnight,
    Evergreen,
}

impl ThemePreset {
    pub const ALL: [Self; 4] = [
        Self::Obsidian,
        Self::Arctic,
        Self::Midnight,
        Self::Evergreen,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Obsidian => "obsidian",
            Self::Arctic => "arctic",
            Self::Midnight => "midnight",
            Self::Evergreen => "evergreen",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Obsidian => "Obsidian",
            Self::Arctic => "Arctic",
            Self::Midnight => "Midnight",
            Self::Evergreen => "Evergreen",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Obsidian => "Deep charcoal glass & muted violet",
            Self::Arctic => "Soft silver light glass & cool blue",
            Self::Midnight => "Deep navy layers & electric blue",
            Self::Evergreen => "Forest-green glass & natural emerald",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Obsidian => Self::Arctic,
            Self::Arctic => Self::Midnight,
            Self::Midnight => Self::Evergreen,
            Self::Evergreen => Self::Obsidian,
        }
    }

    /// Parses a persisted theme ID, mapping legacy names (`forest`, `outpost-dark`) sensibly.
    pub fn from_id(id: Option<&str>) -> Self {
        match id {
            Some("obsidian") => Self::Obsidian,
            Some("arctic") => Self::Arctic,
            Some("midnight") => Self::Midnight,
            Some("evergreen") | Some("forest") => Self::Evergreen,
            _ => Self::Obsidian,
        }
    }

    pub fn palette(self) -> ThemePalette {
        match self {
            // Deep charcoal/twilight glass over violet-tinted voxel castle landscape.
            Self::Obsidian => ThemePalette {
                is_light: false,
                bg_main: Color::srgb(0.055, 0.055, 0.071), // #0E0E12
                bg_scrim: Color::srgba(0.039, 0.035, 0.067, 0.28),
                bg_hero_scrim: Color::srgba(0.031, 0.027, 0.055, 0.30),
                bg_tint_image: Color::srgb(0.95, 0.92, 1.00),
                bg_sidebar: Color::srgba(0.055, 0.051, 0.086, 0.72),
                bg_titlebar: Color::srgba(0.035, 0.031, 0.059, 0.76),
                bg_bottombar: Color::srgba(0.035, 0.031, 0.059, 0.80),
                surface_primary: Color::srgba(0.082, 0.078, 0.125, 0.74),
                surface_elevated: Color::srgba(0.129, 0.122, 0.188, 0.80),
                surface_input: Color::srgba(0.055, 0.051, 0.086, 0.72),
                surface_overlay: Color::srgba(0.020, 0.018, 0.035, 0.76),
                border_subtle: Color::srgba(1.0, 1.0, 1.0, 0.11),
                border_strong: Color::srgba(0.84, 0.78, 1.0, 0.24),
                accent_primary: Color::srgb(0.612, 0.486, 0.961), // #9C7CF5
                accent_hover: Color::srgb(0.706, 0.600, 0.980),   // #B499FA
                accent_subtle_bg: Color::srgba(0.612, 0.486, 0.961, 0.18),
                accent_text_dark: Color::srgb(0.071, 0.047, 0.125),
                text_main: Color::srgb(0.957, 0.953, 0.980),
                text_secondary: Color::srgb(0.761, 0.753, 0.827),
                text_muted: Color::srgb(0.576, 0.569, 0.659),
                success: Color::srgb(0.282, 0.827, 0.580),
                success_bg: Color::srgba(0.282, 0.827, 0.580, 0.16),
                warning: Color::srgb(0.949, 0.690, 0.290),
                warning_bg: Color::srgba(0.949, 0.690, 0.290, 0.16),
                error: Color::srgb(0.965, 0.478, 0.506),
                error_bg: Color::srgba(0.965, 0.478, 0.506, 0.16),
                error_hover: Color::srgb(0.980, 0.580, 0.604),
                info: Color::srgb(0.451, 0.722, 0.965),
                info_bg: Color::srgba(0.451, 0.722, 0.965, 0.16),
            },
            // Frosted silver light glass over cool-tinted voxel castle landscape.
            Self::Arctic => ThemePalette {
                is_light: true,
                bg_main: Color::srgb(0.929, 0.941, 0.961), // #EDF0F5
                bg_scrim: Color::srgba(0.933, 0.949, 0.976, 0.40),
                bg_hero_scrim: Color::srgba(0.945, 0.957, 0.984, 0.38),
                bg_tint_image: Color::srgb(0.96, 0.98, 1.00),
                bg_sidebar: Color::srgba(0.965, 0.976, 0.992, 0.74),
                bg_titlebar: Color::srgba(0.918, 0.933, 0.961, 0.78),
                bg_bottombar: Color::srgba(0.925, 0.941, 0.969, 0.82),
                surface_primary: Color::srgba(0.988, 0.992, 1.000, 0.78),
                surface_elevated: Color::srgba(1.000, 1.000, 1.000, 0.86),
                surface_input: Color::srgba(0.914, 0.929, 0.953, 0.76),
                surface_overlay: Color::srgba(0.086, 0.114, 0.165, 0.46),
                border_subtle: Color::srgba(0.086, 0.114, 0.165, 0.11),
                border_strong: Color::srgba(0.086, 0.114, 0.165, 0.20),
                accent_primary: Color::srgb(0.145, 0.388, 0.922), // #2563EB
                accent_hover: Color::srgb(0.114, 0.306, 0.847),   // #1D4ED8
                accent_subtle_bg: Color::srgba(0.145, 0.388, 0.922, 0.13),
                accent_text_dark: Color::srgb(0.984, 0.992, 1.000),
                text_main: Color::srgb(0.075, 0.098, 0.141),
                text_secondary: Color::srgb(0.247, 0.298, 0.376),
                text_muted: Color::srgb(0.365, 0.424, 0.514),
                success: Color::srgb(0.063, 0.455, 0.247),
                success_bg: Color::srgba(0.082, 0.502, 0.239, 0.12),
                warning: Color::srgb(0.600, 0.310, 0.031),
                warning_bg: Color::srgba(0.706, 0.325, 0.035, 0.12),
                error: Color::srgb(0.702, 0.110, 0.110),
                error_bg: Color::srgba(0.725, 0.110, 0.110, 0.12),
                error_hover: Color::srgb(0.600, 0.106, 0.106),
                info: Color::srgb(0.114, 0.306, 0.725),
                info_bg: Color::srgba(0.114, 0.306, 0.847, 0.11),
            },
            // Deep navy glass over dramatic sunset village & castle towers.
            Self::Midnight => ThemePalette {
                is_light: false,
                bg_main: Color::srgb(0.043, 0.063, 0.118), // #0B101E
                bg_scrim: Color::srgba(0.035, 0.051, 0.110, 0.28),
                bg_hero_scrim: Color::srgba(0.027, 0.039, 0.094, 0.30),
                bg_tint_image: Color::srgb(0.94, 0.92, 1.00),
                bg_sidebar: Color::srgba(0.047, 0.071, 0.137, 0.72),
                bg_titlebar: Color::srgba(0.031, 0.047, 0.094, 0.76),
                bg_bottombar: Color::srgba(0.031, 0.047, 0.094, 0.80),
                surface_primary: Color::srgba(0.075, 0.110, 0.200, 0.74),
                surface_elevated: Color::srgba(0.114, 0.165, 0.282, 0.80),
                surface_input: Color::srgba(0.047, 0.071, 0.137, 0.72),
                surface_overlay: Color::srgba(0.020, 0.031, 0.067, 0.78),
                border_subtle: Color::srgba(0.650, 0.770, 0.990, 0.12),
                border_strong: Color::srgba(0.650, 0.770, 0.990, 0.25),
                accent_primary: Color::srgb(0.329, 0.616, 0.973), // #549DF8
                accent_hover: Color::srgb(0.451, 0.706, 0.988),
                accent_subtle_bg: Color::srgba(0.329, 0.616, 0.973, 0.18),
                accent_text_dark: Color::srgb(0.031, 0.067, 0.141),
                text_main: Color::srgb(0.941, 0.961, 0.996),
                text_secondary: Color::srgb(0.737, 0.800, 0.902),
                text_muted: Color::srgb(0.553, 0.627, 0.757),
                success: Color::srgb(0.259, 0.820, 0.569),
                success_bg: Color::srgba(0.259, 0.820, 0.569, 0.16),
                warning: Color::srgb(0.945, 0.678, 0.271),
                warning_bg: Color::srgba(0.945, 0.678, 0.271, 0.16),
                error: Color::srgb(0.965, 0.478, 0.506),
                error_bg: Color::srgba(0.965, 0.478, 0.506, 0.16),
                error_hover: Color::srgb(0.980, 0.580, 0.604),
                info: Color::srgb(0.427, 0.729, 0.980),
                info_bg: Color::srgba(0.427, 0.729, 0.980, 0.16),
            },
            // Deep forest-green glass over emerald-tinted voxel castle landscape.
            Self::Evergreen => ThemePalette {
                is_light: false,
                bg_main: Color::srgb(0.047, 0.075, 0.063), // #0C1310
                bg_scrim: Color::srgba(0.035, 0.063, 0.051, 0.28),
                bg_hero_scrim: Color::srgba(0.027, 0.055, 0.043, 0.30),
                bg_tint_image: Color::srgb(0.90, 1.00, 0.94),
                bg_sidebar: Color::srgba(0.055, 0.090, 0.075, 0.72),
                bg_titlebar: Color::srgba(0.035, 0.059, 0.047, 0.76),
                bg_bottombar: Color::srgba(0.035, 0.059, 0.047, 0.80),
                surface_primary: Color::srgba(0.082, 0.133, 0.110, 0.74),
                surface_elevated: Color::srgba(0.122, 0.184, 0.153, 0.80),
                surface_input: Color::srgba(0.055, 0.090, 0.075, 0.72),
                surface_overlay: Color::srgba(0.020, 0.039, 0.031, 0.78),
                border_subtle: Color::srgba(0.700, 0.900, 0.780, 0.12),
                border_strong: Color::srgba(0.700, 0.900, 0.780, 0.24),
                accent_primary: Color::srgb(0.204, 0.827, 0.600), // #34D399
                accent_hover: Color::srgb(0.322, 0.890, 0.682),
                accent_subtle_bg: Color::srgba(0.204, 0.827, 0.600, 0.18),
                accent_text_dark: Color::srgb(0.035, 0.102, 0.075),
                text_main: Color::srgb(0.953, 0.965, 0.945),
                text_secondary: Color::srgb(0.749, 0.796, 0.753),
                text_muted: Color::srgb(0.557, 0.635, 0.584),
                success: Color::srgb(0.259, 0.835, 0.588),
                success_bg: Color::srgba(0.259, 0.835, 0.588, 0.16),
                warning: Color::srgb(0.945, 0.682, 0.278),
                warning_bg: Color::srgba(0.945, 0.682, 0.278, 0.16),
                error: Color::srgb(0.965, 0.478, 0.506),
                error_bg: Color::srgba(0.965, 0.478, 0.506, 0.16),
                error_hover: Color::srgb(0.980, 0.580, 0.604),
                info: Color::srgb(0.380, 0.722, 0.925),
                info_bg: Color::srgba(0.380, 0.722, 0.925, 0.16),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemePalette {
    pub is_light: bool,
    pub bg_main: Color,
    pub bg_scrim: Color,
    pub bg_hero_scrim: Color,
    pub bg_tint_image: Color,
    pub bg_sidebar: Color,
    pub bg_titlebar: Color,
    pub bg_bottombar: Color,
    pub surface_primary: Color,
    pub surface_elevated: Color,
    pub surface_input: Color,
    pub surface_overlay: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub accent_primary: Color,
    pub accent_hover: Color,
    pub accent_subtle_bg: Color,
    pub accent_text_dark: Color,
    pub text_main: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub success: Color,
    pub success_bg: Color,
    pub warning: Color,
    pub warning_bg: Color,
    pub error: Color,
    pub error_bg: Color,
    pub error_hover: Color,
    pub info: Color,
    pub info_bg: Color,
}

#[allow(dead_code)]
pub mod metrics {
    use bevy::prelude::{BorderRadius, Val};

    pub const TITLEBAR_HEIGHT: f32 = 42.0;
    pub const SIDEBAR_WIDTH: f32 = 228.0;
    pub const SIDEBAR_COLLAPSED_WIDTH: f32 = 70.0;

    pub const RADIUS_SM: f32 = 8.0;
    pub const RADIUS_MD: f32 = 12.0;
    pub const RADIUS_LG: f32 = 16.0;
    pub const RADIUS_PILL: f32 = 999.0;

    pub const BTN_HEIGHT_SM: f32 = 28.0;
    pub const BTN_HEIGHT_MD: f32 = 34.0;
    pub const BTN_HEIGHT_LG: f32 = 44.0;

    pub const SPACE_XS: f32 = 6.0;
    pub const SPACE_SM: f32 = 10.0;
    pub const SPACE_MD: f32 = 14.0;
    pub const SPACE_LG: f32 = 20.0;
    pub const SPACE_XL: f32 = 24.0;

    pub fn radius(px: f32) -> BorderRadius {
        BorderRadius::all(Val::Px(px))
    }
}

#[derive(Resource, Clone)]
pub struct OutpostFonts {
    pub regular: Handle<Font>,
    pub semibold: Handle<Font>,
    pub bold: Handle<Font>,
    pub mono: Handle<Font>,
}

impl OutpostFonts {
    pub fn load(fonts: &mut Assets<Font>) -> Self {
        let load_win_font = |fonts: &mut Assets<Font>, path: &str| -> Option<Handle<Font>> {
            let bytes = std::fs::read(Path::new(path)).ok()?;
            let font = Font::from_bytes(bytes);
            Some(fonts.add(font))
        };

        let regular = load_win_font(fonts, r"C:\Windows\Fonts\segoeui.ttf").unwrap_or_default();
        let semibold = load_win_font(fonts, r"C:\Windows\Fonts\segoeuisl.ttf")
            .unwrap_or_else(|| regular.clone());
        let bold = load_win_font(fonts, r"C:\Windows\Fonts\segoeuib.ttf")
            .unwrap_or_else(|| semibold.clone());
        let mono = load_win_font(fonts, r"C:\Windows\Fonts\consola.ttf")
            .unwrap_or_else(|| regular.clone());

        Self {
            regular,
            semibold,
            bold,
            mono,
        }
    }

    pub fn heading_xl(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.bold.clone()),
            font_size: FontSize::Px(28.0),
            ..default()
        }
    }

    pub fn heading_lg(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.bold.clone()),
            font_size: FontSize::Px(20.0),
            ..default()
        }
    }

    pub fn heading_md(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.semibold.clone()),
            font_size: FontSize::Px(15.0),
            ..default()
        }
    }

    pub fn body(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.regular.clone()),
            font_size: FontSize::Px(13.5),
            ..default()
        }
    }

    pub fn body_sm(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.regular.clone()),
            font_size: FontSize::Px(12.0),
            ..default()
        }
    }

    pub fn label(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.semibold.clone()),
            font_size: FontSize::Px(13.0),
            ..default()
        }
    }

    pub fn caption(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.regular.clone()),
            font_size: FontSize::Px(11.5),
            ..default()
        }
    }

    pub fn mono_sm(&self) -> TextFont {
        TextFont {
            font: FontSource::Handle(self.mono.clone()),
            font_size: FontSize::Px(12.0),
            ..default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn alpha_blend(fg: Color, bg: Color) -> Color {
        let f = fg.to_srgba();
        let b = bg.to_srgba();
        let a = f.alpha;
        Color::srgb(
            f.red * a + b.red * (1.0 - a),
            f.green * a + b.green * (1.0 - a),
            f.blue * a + b.blue * (1.0 - a),
        )
    }

    fn relative_luminance(color: Color) -> f32 {
        let s = color.to_srgba();
        let lin = |c: f32| {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(s.red) + 0.7152 * lin(s.green) + 0.0722 * lin(s.blue)
    }

    fn contrast_ratio(a: Color, b: Color) -> f32 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (l1, l2) = if la >= lb { (la, lb) } else { (lb, la) };
        (l1 + 0.05) / (l2 + 0.05)
    }

    #[test]
    fn all_four_presets_have_unique_ids_labels_and_roundtrip() {
        let mut ids = HashSet::new();
        let mut labels = HashSet::new();
        for preset in ThemePreset::ALL {
            assert!(ids.insert(preset.id()), "duplicate id: {}", preset.id());
            assert!(
                labels.insert(preset.label()),
                "duplicate label: {}",
                preset.label()
            );
            assert!(!preset.description().is_empty());
            assert_eq!(ThemePreset::from_id(Some(preset.id())), preset);
        }
        assert_eq!(ids.len(), 4);
        assert!(ThemePreset::Arctic.palette().is_light);
        assert!(!ThemePreset::Obsidian.palette().is_light);
        assert!(!ThemePreset::Midnight.palette().is_light);
        assert!(!ThemePreset::Evergreen.palette().is_light);
    }

    #[test]
    fn legacy_and_invalid_theme_ids_map_cleanly() {
        assert_eq!(ThemePreset::from_id(Some("forest")), ThemePreset::Evergreen);
        for bad in [
            None,
            Some(""),
            Some("unknown"),
            Some("outpost-dark"),
            Some("minimal"),
        ] {
            assert_eq!(ThemePreset::from_id(bad), ThemePreset::Obsidian);
        }
    }

    #[test]
    fn palettes_meet_full_usage_to_background_contrast_matrix() {
        let mut accents = Vec::new();
        let mut bgs = Vec::new();
        for preset in ThemePreset::ALL {
            let p = preset.palette();
            assert!(!accents.contains(&p.accent_primary));
            assert!(!bgs.contains(&p.bg_main));
            accents.push(p.accent_primary);
            bgs.push(p.bg_main);

            // Composite translucent surfaces over bg_main just like the Bevy renderer does
            let sidebar = alpha_blend(p.bg_sidebar, p.bg_main);
            let titlebar = alpha_blend(p.bg_titlebar, p.bg_main);
            let surf_pri = alpha_blend(p.surface_primary, p.bg_main);
            let surf_elev = alpha_blend(p.surface_elevated, p.bg_main);
            let surf_inp = alpha_blend(p.surface_input, p.bg_main);

            for (bg_name, bg) in [
                ("bg_main", p.bg_main),
                ("bg_sidebar", sidebar),
                ("bg_titlebar", titlebar),
                ("surface_primary", surf_pri),
                ("surface_elevated", surf_elev),
                ("surface_input", surf_inp),
            ] {
                let c_main = contrast_ratio(p.text_main, bg);
                let c_sec = contrast_ratio(p.text_secondary, bg);
                let c_mut = contrast_ratio(p.text_muted, bg);
                assert!(
                    c_main >= 7.0,
                    "{preset:?} text_main on {bg_name}: {c_main:.2}"
                );
                assert!(
                    c_sec >= 4.5,
                    "{preset:?} text_secondary on {bg_name}: {c_sec:.2}"
                );
                assert!(
                    c_mut >= 3.0,
                    "{preset:?} text_muted on {bg_name}: {c_mut:.2}"
                );
            }

            // Primary button text contrast (normal + hover)
            let c_btn = contrast_ratio(p.accent_text_dark, p.accent_primary);
            let c_btn_h = contrast_ratio(p.accent_text_dark, p.accent_hover);
            assert!(c_btn >= 4.5, "{preset:?} accent btn contrast: {c_btn:.2}");
            assert!(
                c_btn_h >= 4.5,
                "{preset:?} accent hover contrast: {c_btn_h:.2}"
            );

            // Theme-aware semantic colors on primary surface + blended pill background
            for (name, fg, pill_bg) in [
                ("success", p.success, p.success_bg),
                ("warning", p.warning, p.warning_bg),
                ("error", p.error, p.error_bg),
                ("info", p.info, p.info_bg),
            ] {
                let c_surf = contrast_ratio(fg, surf_pri);
                let c_pill = contrast_ratio(fg, alpha_blend(pill_bg, surf_pri));
                assert!(
                    c_surf >= 4.5,
                    "{preset:?} {name} on surface_primary: {c_surf:.2}"
                );
                assert!(
                    c_pill >= 4.5,
                    "{preset:?} {name} on blended pill bg: {c_pill:.2}"
                );
            }
        }
    }

    #[test]
    fn active_theme_resource_and_cache_switch_cleanly() {
        let mut res = ActiveTheme::new(ThemePreset::Obsidian);
        assert_eq!(res.preset, ThemePreset::Obsidian);
        for preset in ThemePreset::ALL {
            res.set(preset);
            assert_eq!(res.preset, preset);
            assert_eq!(res.palette, preset.palette());
            set_active_theme(preset);
            assert_eq!(active(), preset.palette());
        }
    }

    #[test]
    fn theme_preset_persists_and_restores_via_config() {
        let mut cfg = outpost_launcher_core::config::OutpostLauncherConfig::default();
        assert_eq!(
            ThemePreset::from_id(cfg.theme_preset.as_deref()),
            ThemePreset::Obsidian
        );
        for preset in ThemePreset::ALL {
            cfg.theme_preset = Some(preset.id().to_owned());
            let json = serde_json::to_string(&cfg).expect("serialize config");
            let restored: outpost_launcher_core::config::OutpostLauncherConfig =
                serde_json::from_str(&json).expect("deserialize config");
            assert_eq!(
                ThemePreset::from_id(restored.theme_preset.as_deref()),
                preset
            );
        }
    }
}
