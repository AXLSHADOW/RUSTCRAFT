    //! Centralized, rebuild-safe keyboard focus management for OUTPOST Launcher.
//!
//! Because OUTPOST rebuilds its Bevy UI tree when `state.ui_dirty` is set,
//! raw `Entity` handles are ephemeral. Instead, `FocusManager` identifies the
//! currently focused control by `(FocusScope, OutpostAction, occurrence_index)`
//! and resolves it against the live DOM-ordered `Focusable` hierarchy on each
//! input event and visual sync pass.

use bevy::prelude::*;

use crate::state::OutpostAction;
use crate::theme::ThemePalette;

/// Focus containment scope. When a modal or confirmation dialog is open,
/// traversal and activation are strictly confined to that dialog's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusScope {
    #[default]
    Main,
    CreateModal,
    ConfirmDialog,
}

/// Logical control kind for keyboard activation rules and focus ring styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKind {
    Button,
    ThemeCard,
    Toggle,
    TextInput,
}

/// Marker component placed on every keyboard-accessible interactive control.
/// Purely decorative nodes, drag handles, and scrollbar tracks omit this component.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Focusable {
    pub scope: FocusScope,
    pub kind: FocusKind,
    pub disabled: bool,
}

impl Focusable {
    pub const fn button(disabled: bool) -> Self {
        Self {
            scope: FocusScope::Main,
            kind: FocusKind::Button,
            disabled,
        }
    }

    pub const fn button_in(scope: FocusScope, disabled: bool) -> Self {
        Self {
            scope,
            kind: FocusKind::Button,
            disabled,
        }
    }

    pub const fn theme_card() -> Self {
        Self {
            scope: FocusScope::Main,
            kind: FocusKind::ThemeCard,
            disabled: false,
        }
    }

    pub const fn toggle() -> Self {
        Self {
            scope: FocusScope::Main,
            kind: FocusKind::Toggle,
            disabled: false,
        }
    }

    pub const fn text_input(scope: FocusScope) -> Self {
        Self {
            scope,
            kind: FocusKind::TextInput,
            disabled: false,
        }
    }
}

/// Stable, rebuild-safe identifier for a focused control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusTarget {
    pub scope: FocusScope,
    pub action: OutpostAction,
    /// Disambiguates controls that share the same `OutpostAction` on one screen
    /// (e.g. hero Play button vs bottom dock Play button).
    pub occurrence: usize,
}

/// Snapshot of a single focusable control in visual/DOM order.
#[derive(Debug, Clone)]
pub struct FocusEntry {
    pub entity: Entity,
    pub target: FocusTarget,
    pub kind: FocusKind,
    pub disabled: bool,
    pub visible: bool,
}

impl FocusEntry {
    pub fn is_focusable(&self, active_scope: FocusScope) -> bool {
        self.target.scope == active_scope && !self.disabled && self.visible
    }
}

/// Authoritative keyboard focus manager resource.
#[derive(Resource, Debug, Default)]
pub struct FocusManager {
    pub current: Option<FocusTarget>,
    /// Saved focus target from `FocusScope::Main` before a dialog opened.
    pub return_focus: Option<FocusTarget>,
    /// Set by keyboard navigation so the scroll system brings the focused node into view.
    pub scroll_to_focused: bool,
    /// Last active scope observed, used to detect dialog open/close transitions safely.
    pub last_scope: FocusScope,
}

impl FocusManager {
    pub fn active_scope(confirm_open: bool, create_modal_open: bool) -> FocusScope {
        if confirm_open {
            FocusScope::ConfirmDialog
        } else if create_modal_open {
            FocusScope::CreateModal
        } else {
            FocusScope::Main
        }
    }

    /// Returns the index in `entries` matching the current target (if still valid, visible,
    /// enabled, and inside `active_scope`). Falls back to first matching action in scope.
    pub fn resolve_index(&self, entries: &[FocusEntry], active_scope: FocusScope) -> Option<usize> {
        let target = self.current.as_ref()?;
        if target.scope != active_scope {
            return None;
        }
        // Exact match on (scope, action, occurrence)
        if let Some(idx) = entries.iter().position(|e| {
            e.is_focusable(active_scope)
                && e.target.action == target.action
                && e.target.occurrence == target.occurrence
        }) {
            return Some(idx);
        }
        // Fallback match on action (e.g. if another duplicate button appeared/disappeared)
        entries
            .iter()
            .position(|e| e.is_focusable(active_scope) && e.target.action == target.action)
    }

    /// Moves focus forward (`delta = 1`) or backward (`delta = -1`), wrapping at both ends,
    /// skipping disabled and hidden controls and staying strictly inside `active_scope`.
    pub fn step<'a>(
        &mut self,
        entries: &'a [FocusEntry],
        active_scope: FocusScope,
        forward: bool,
    ) -> Option<&'a FocusEntry> {
        let eligible: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.is_focusable(active_scope))
            .map(|(i, _)| i)
            .collect();

        if eligible.is_empty() {
            self.current = None;
            return None;
        }

        let current_entry_idx = self.resolve_index(entries, active_scope);
        let next_pos =
            match current_entry_idx.and_then(|idx| eligible.iter().position(|&i| i == idx)) {
                None => {
                    if forward {
                        0
                    } else {
                        eligible.len() - 1
                    }
                }
                Some(pos) => {
                    if forward {
                        (pos + 1) % eligible.len()
                    } else if pos == 0 {
                        eligible.len() - 1
                    } else {
                        pos - 1
                    }
                }
            };

        let chosen = &entries[eligible[next_pos]];
        self.current = Some(chosen.target.clone());
        self.scroll_to_focused = true;
        Some(chosen)
    }

    /// Validates `self.current` against `entries` after a UI rebuild or screen change.
    /// Never leaves a stale or disabled target active.
    pub fn validate(&mut self, entries: &[FocusEntry], active_scope: FocusScope) {
        if self.current.is_some() && self.resolve_index(entries, active_scope).is_none() {
            self.current = None;
        }
    }

    /// Called when opening a modal dialog. Saves the previous main-screen focus target
    /// so it can be restored when the dialog closes.
    pub fn enter_dialog(&mut self, scope: FocusScope, initial_action: Option<OutpostAction>) {
        if self.last_scope == FocusScope::Main {
            self.return_focus = self.current.clone();
        }
        self.last_scope = scope;
        self.current = initial_action.map(|action| FocusTarget {
            scope,
            action,
            occurrence: 0,
        });
        self.scroll_to_focused = false;
    }

    /// Called when closing a modal dialog. Restores `return_focus` if it still exists
    /// and is enabled; otherwise clears focus (next Tab picks the first valid control).
    pub fn exit_dialog(&mut self, entries: &[FocusEntry]) {
        self.last_scope = FocusScope::Main;
        if let Some(prev) = self.return_focus.take() {
            self.current = Some(prev);
            if self.resolve_index(entries, FocusScope::Main).is_none() {
                // Fall back to the first enabled control in Main if the opener was despawned/removed.
                self.current = entries
                    .iter()
                    .find(|e| e.is_focusable(FocusScope::Main))
                    .map(|e| e.target.clone());
            }
        } else {
            self.current = None;
        }
    }

    /// Clears focus indicator explicitly (e.g. Escape when no dialog or input is active).
    pub fn clear(&mut self) {
        self.current = None;
        self.scroll_to_focused = false;
    }

    /// Resets focus cleanly when switching tabs so no stale target from the prior tab lingers.
    #[allow(dead_code)]
    pub fn on_screen_change(&mut self, next_action: Option<OutpostAction>) {
        self.last_scope = FocusScope::Main;
        self.current = next_action.map(|action| FocusTarget {
            scope: FocusScope::Main,
            action,
            occurrence: 0,
        });
        self.scroll_to_focused = false;
    }

    /// Returns whether a key press (`Enter` or `Space`) should activate the focused control.
    pub fn should_activate(kind: FocusKind, is_space: bool, text_input_editing: bool) -> bool {
        if text_input_editing {
            return false;
        }
        match kind {
            FocusKind::Button | FocusKind::ThemeCard | FocusKind::Toggle => true,
            FocusKind::TextInput => !is_space,
        }
    }
}

/// Computes a high-contrast, theme-consistent keyboard focus ring color from existing theme tokens.
/// Works across all themes (Obsidian, Arctic, Midnight, Evergreen).
pub fn focus_ring_color(palette: &ThemePalette, is_danger: bool) -> Color {
    if is_danger {
        palette.error
    } else {
        palette.accent_hover
    }
}

/// Computes the updated logical `scroll_y` needed to keep an element inside a vertical
/// scroll viewport with `margin` logical px breathing room.
///
/// All parameters must already be converted to **logical pixels** (i.e. multiplied by
/// `ComputedNode::inverse_scale_factor()` so 125%/150% DPI scaling stays accurate).
/// Returns `None` if the element is already fully visible within the margin or layout
/// dimensions are not yet computed.
pub fn compute_scroll_adjustment(
    current_scroll_y: f32,
    viewport_center_y: f32,
    viewport_height: f32,
    elem_center_y: f32,
    elem_height: f32,
    margin: f32,
) -> Option<f32> {
    if viewport_height <= 1.0 || elem_height <= 0.5 {
        return None;
    }
    let c_top = viewport_center_y - viewport_height * 0.5;
    let c_bottom = c_top + viewport_height;
    let e_top = elem_center_y - elem_height * 0.5;
    let e_bottom = e_top + elem_height;
    if e_top < c_top + margin {
        Some((current_scroll_y - (c_top + margin - e_top)).max(0.0))
    } else if e_bottom > c_bottom - margin {
        Some(current_scroll_y + (e_bottom - (c_bottom - margin)))
    } else {
        None
    }
}

/// Collects all `Focusable` controls under `roots` in exact Bevy DOM/visual order,
/// skipping nodes with `Display::None` or `Visibility::Hidden` and their subtrees.
pub fn collect_focus_entries(
    roots: &[Entity],
    active_scope: FocusScope,
    children_q: &Query<&Children>,
    node_q: &Query<(
        &Focusable,
        &OutpostAction,
        Option<&Node>,
        Option<&Visibility>,
    )>,
    hidden_q: &Query<(Option<&Node>, Option<&Visibility>)>,
) -> Vec<FocusEntry> {
    use std::collections::HashMap;
    let mut entries = Vec::new();
    let mut seen_counts: HashMap<OutpostActionKey, usize> = HashMap::new();

    for &root in roots {
        walk_entity(
            root,
            active_scope,
            true,
            children_q,
            node_q,
            hidden_q,
            &mut seen_counts,
            &mut entries,
        );
    }
    entries
}

/// Lightweight discriminant wrapper for counting duplicate `OutpostAction` occurrences
/// without requiring `Hash` on `OutpostAction`.
#[derive(PartialEq, Eq)]
struct OutpostActionKey(OutpostAction);

impl std::hash::Hash for OutpostActionKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.0).hash(state);
        match &self.0 {
            OutpostAction::SwitchTab(t) => (*t as u8).hash(state),
            OutpostAction::SetLaunchMode(m) => (*m as u8).hash(state),
            OutpostAction::SetHomeViewMode(v) => (*v as u8).hash(state),
            OutpostAction::SwitchAccount(k) => k.hash(state),
            OutpostAction::RequestRemoveAccount(k) => k.hash(state),
            OutpostAction::SelectOfflineProfile(id) => id.hash(state),
            OutpostAction::RenameOfflineProfile(id) => id.hash(state),
            OutpostAction::RequestDeleteOfflineProfile(id) => id.hash(state),
            OutpostAction::SelectInstallation(id) => id.hash(state),
            OutpostAction::VerifyOrRepairInstallation(id) => id.hash(state),
            OutpostAction::DuplicateInstallation(id) => id.hash(state),
            OutpostAction::RequestDeleteInstallation(id) => id.hash(state),
            OutpostAction::SelectManifestVersion(v) => v.hash(state),
            OutpostAction::SetVersionCategory(c) => (*c as u8).hash(state),
            OutpostAction::DownloadRequiredJava(m) => m.hash(state),
            OutpostAction::RequestRemoveManagedJava(p, m) => {
                p.hash(state);
                m.hash(state);
            }
            OutpostAction::SetRamPreset(mb) => mb.hash(state),
            OutpostAction::SetResolutionPreset(w, h) => {
                w.hash(state);
                h.hash(state);
            }
            OutpostAction::SetThemePreset(id) => id.hash(state),
            OutpostAction::FocusInput(f) => (*f as u8).hash(state),
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_entity(
    entity: Entity,
    active_scope: FocusScope,
    ancestor_visible: bool,
    children_q: &Query<&Children>,
    node_q: &Query<(
        &Focusable,
        &OutpostAction,
        Option<&Node>,
        Option<&Visibility>,
    )>,
    hidden_q: &Query<(Option<&Node>, Option<&Visibility>)>,
    seen_counts: &mut std::collections::HashMap<OutpostActionKey, usize>,
    entries: &mut Vec<FocusEntry>,
) {
    let mut is_visible = ancestor_visible;
    if let Ok((node_opt, vis_opt)) = hidden_q.get(entity) {
        if node_opt.is_some_and(|n| n.display == Display::None)
            || vis_opt.is_some_and(|v| *v == Visibility::Hidden)
        {
            is_visible = false;
        }
    }
    if !is_visible {
        return;
    }

    if let Ok((focusable, action, node_opt, vis_opt)) = node_q.get(entity) {
        let self_visible = node_opt.is_none_or(|n| n.display != Display::None)
            && vis_opt.is_none_or(|v| *v != Visibility::Hidden);
        if self_visible && focusable.scope == active_scope {
            let count = seen_counts
                .entry(OutpostActionKey(action.clone()))
                .or_insert(0);
            let occurrence = *count;
            *count += 1;
            entries.push(FocusEntry {
                entity,
                target: FocusTarget {
                    scope: focusable.scope,
                    action: action.clone(),
                    occurrence,
                },
                kind: focusable.kind,
                disabled: focusable.disabled,
                visible: true,
            });
        }
    }

    if let Ok(children) = children_q.get(entity) {
        for child in children.iter() {
            walk_entity(
                child,
                active_scope,
                is_visible,
                children_q,
                node_q,
                hidden_q,
                seen_counts,
                entries,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LauncherTab;
    use crate::theme::ThemePreset;

    fn entry(
        idx: u32,
        scope: FocusScope,
        action: OutpostAction,
        occurrence: usize,
        kind: FocusKind,
        disabled: bool,
        visible: bool,
    ) -> FocusEntry {
        FocusEntry {
            entity: Entity::from_bits(idx as u64 + 1),
            target: FocusTarget {
                scope,
                action,
                occurrence,
            },
            kind,
            disabled,
            visible,
        }
    }

    #[test]
    fn forward_and_reverse_traversal_wraps_at_both_ends() {
        let entries = vec![
            entry(
                0,
                FocusScope::Main,
                OutpostAction::SwitchTab(LauncherTab::Play),
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                1,
                FocusScope::Main,
                OutpostAction::SwitchTab(LauncherTab::Accounts),
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                2,
                FocusScope::Main,
                OutpostAction::SwitchTab(LauncherTab::Settings),
                0,
                FocusKind::Button,
                false,
                true,
            ),
        ];
        let mut fm = FocusManager::default();

        // First Tab focuses index 0
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Play)
        );
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Accounts)
        );
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Settings)
        );
        // Wrap forward -> Play
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Play)
        );
        // Wrap backward -> Settings
        assert_eq!(
            fm.step(&entries, FocusScope::Main, false)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Settings)
        );
        assert_eq!(
            fm.step(&entries, FocusScope::Main, false)
                .unwrap()
                .target
                .action,
            OutpostAction::SwitchTab(LauncherTab::Accounts)
        );
    }

    #[test]
    fn skips_disabled_and_hidden_controls() {
        let entries = vec![
            entry(
                0,
                FocusScope::Main,
                OutpostAction::RamDown,
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                1,
                FocusScope::Main,
                OutpostAction::RamUp,
                0,
                FocusKind::Button,
                true,
                true,
            ),
            entry(
                2,
                FocusScope::Main,
                OutpostAction::ToggleSnapshots,
                0,
                FocusKind::Toggle,
                false,
                false,
            ),
            entry(
                3,
                FocusScope::Main,
                OutpostAction::OpenMinecraftDir,
                0,
                FocusKind::Button,
                false,
                true,
            ),
        ];
        let mut fm = FocusManager::default();
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::RamDown
        );
        assert_eq!(
            fm.step(&entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::OpenMinecraftDir
        );
        assert_eq!(
            fm.step(&entries, FocusScope::Main, false)
                .unwrap()
                .target
                .action,
            OutpostAction::RamDown
        );
    }

    #[test]
    fn dialog_scope_isolates_focus_and_restores_on_close() {
        let main_entries = vec![
            entry(
                0,
                FocusScope::Main,
                OutpostAction::OpenMinecraftDir,
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                1,
                FocusScope::Main,
                OutpostAction::RequestResetSettings,
                0,
                FocusKind::Button,
                false,
                true,
            ),
        ];
        let dialog_entries = vec![
            entry(
                10,
                FocusScope::ConfirmDialog,
                OutpostAction::ConfirmDialogCancel,
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                11,
                FocusScope::ConfirmDialog,
                OutpostAction::ConfirmDialogAccept,
                0,
                FocusKind::Button,
                false,
                true,
            ),
        ];

        let mut fm = FocusManager::default();
        fm.step(&main_entries, FocusScope::Main, true);
        fm.step(&main_entries, FocusScope::Main, true);
        assert_eq!(
            fm.current.as_ref().unwrap().action,
            OutpostAction::RequestResetSettings
        );

        fm.enter_dialog(
            FocusScope::ConfirmDialog,
            Some(OutpostAction::ConfirmDialogCancel),
        );
        assert_eq!(
            fm.resolve_index(&dialog_entries, FocusScope::ConfirmDialog),
            Some(0)
        );
        // Main entries cannot be resolved while ConfirmDialog is active
        assert_eq!(
            fm.resolve_index(&main_entries, FocusScope::ConfirmDialog),
            None
        );
        assert_eq!(
            fm.step(&dialog_entries, FocusScope::ConfirmDialog, true)
                .unwrap()
                .target
                .action,
            OutpostAction::ConfirmDialogAccept
        );

        // Close dialog -> restores RequestResetSettings
        fm.exit_dialog(&main_entries);
        assert_eq!(
            fm.current.as_ref().unwrap().action,
            OutpostAction::RequestResetSettings
        );
    }

    #[test]
    fn exit_dialog_falls_back_when_opener_was_removed() {
        let main_after = vec![entry(
            0,
            FocusScope::Main,
            OutpostAction::FetchManifest,
            0,
            FocusKind::Button,
            false,
            true,
        )];
        let mut fm = FocusManager::default();
        fm.current = Some(FocusTarget {
            scope: FocusScope::Main,
            action: OutpostAction::OpenCreateInstallModal,
            occurrence: 0,
        });
        fm.enter_dialog(
            FocusScope::CreateModal,
            Some(OutpostAction::CloseCreateInstallModal),
        );
        fm.exit_dialog(&main_after);
        assert_eq!(
            fm.current.as_ref().unwrap().action,
            OutpostAction::FetchManifest
        );
    }

    #[test]
    fn invalid_or_despawned_target_is_cleared_safely() {
        let entries = vec![entry(
            0,
            FocusScope::Main,
            OutpostAction::FetchManifest,
            0,
            FocusKind::Button,
            false,
            true,
        )];
        let mut fm = FocusManager::default();
        fm.current = Some(FocusTarget {
            scope: FocusScope::Main,
            action: OutpostAction::ClearDownloadCache,
            occurrence: 0,
        });
        fm.validate(&entries, FocusScope::Main);
        assert!(fm.current.is_none());
    }

    #[test]
    fn activation_rules_preserve_text_input_typing() {
        assert!(FocusManager::should_activate(
            FocusKind::Button,
            false,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::Button,
            true,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::ThemeCard,
            false,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::ThemeCard,
            true,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::Toggle,
            false,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::Toggle,
            true,
            false
        ));
        assert!(FocusManager::should_activate(
            FocusKind::TextInput,
            false,
            false
        ));
        assert!(!FocusManager::should_activate(
            FocusKind::TextInput,
            true,
            false
        ));
        // When typing inside a text input, neither Enter nor Space activates focus targets
        assert!(!FocusManager::should_activate(
            FocusKind::Button,
            false,
            true
        ));
        assert!(!FocusManager::should_activate(
            FocusKind::Button,
            true,
            true
        ));
    }

    #[test]
    fn screen_change_and_theme_switch_keep_valid_focus() {
        let mut fm = FocusManager::default();
        fm.on_screen_change(Some(OutpostAction::SwitchTab(LauncherTab::Settings)));
        assert_eq!(
            fm.current.as_ref().unwrap().action,
            OutpostAction::SwitchTab(LauncherTab::Settings)
        );

        let theme_entries: Vec<FocusEntry> = ThemePreset::ALL
            .iter()
            .enumerate()
            .map(|(i, p)| {
                entry(
                    i as u32,
                    FocusScope::Main,
                    OutpostAction::SetThemePreset(p.id().to_owned()),
                    0,
                    FocusKind::ThemeCard,
                    false,
                    true,
                )
            })
            .collect();
        // Focus Obsidian theme card, simulate UI rebuild after switching theme
        fm.current = Some(FocusTarget {
            scope: FocusScope::Main,
            action: OutpostAction::SetThemePreset(ThemePreset::Arctic.id().to_owned()),
            occurrence: 0,
        });
        assert_eq!(fm.resolve_index(&theme_entries, FocusScope::Main), Some(1));
        assert_eq!(
            fm.step(&theme_entries, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::SetThemePreset(ThemePreset::Midnight.id().to_owned())
        );
    }

    #[test]
    fn focus_ring_color_is_opaque_and_distinct_for_all_themes() {
        for preset in ThemePreset::ALL {
            let p = preset.palette();
            let ring = focus_ring_color(&p, false);
            assert!(ring.alpha() >= 0.99);
            assert_ne!(ring, p.bg_main);
            let danger_ring = focus_ring_color(&p, true);
            assert_eq!(danger_ring, p.error);
        }
    }

    #[test]
    fn duplicate_actions_disambiguate_by_occurrence_and_restore_exact_match() {
        let entries = vec![
            entry(
                0,
                FocusScope::Main,
                OutpostAction::PlayOrInstall,
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                1,
                FocusScope::Main,
                OutpostAction::OpenCreateInstallModal,
                0,
                FocusKind::Button,
                false,
                true,
            ),
            entry(
                2,
                FocusScope::Main,
                OutpostAction::PlayOrInstall,
                1,
                FocusKind::Button,
                false,
                true,
            ),
        ];
        let mut fm = FocusManager::default();
        fm.current = Some(FocusTarget {
            scope: FocusScope::Main,
            action: OutpostAction::PlayOrInstall,
            occurrence: 1,
        });
        assert_eq!(fm.resolve_index(&entries, FocusScope::Main), Some(2));
        // Dialog open -> close restores exact occurrence 1, not occurrence 0
        fm.enter_dialog(
            FocusScope::CreateModal,
            Some(OutpostAction::CloseCreateInstallModal),
        );
        fm.exit_dialog(&entries);
        assert_eq!(fm.current.as_ref().unwrap().occurrence, 1);
        assert_eq!(fm.resolve_index(&entries, FocusScope::Main), Some(2));
    }

    #[test]
    fn resolve_index_falls_back_when_duplicate_count_shrinks() {
        let entries_after = vec![entry(
            0,
            FocusScope::Main,
            OutpostAction::PlayOrInstall,
            0,
            FocusKind::Button,
            false,
            true,
        )];
        let fm = FocusManager {
            current: Some(FocusTarget {
                scope: FocusScope::Main,
                action: OutpostAction::PlayOrInstall,
                occurrence: 1,
            }),
            ..Default::default()
        };
        assert_eq!(fm.resolve_index(&entries_after, FocusScope::Main), Some(0));
    }

    #[test]
    fn empty_and_single_control_scopes_handle_traversal_safely() {
        let mut fm = FocusManager::default();
        assert!(fm.step(&[], FocusScope::Main, true).is_none());
        assert!(fm.step(&[], FocusScope::Main, false).is_none());
        assert!(fm.current.is_none());

        let single = vec![entry(
            0,
            FocusScope::Main,
            OutpostAction::FetchManifest,
            0,
            FocusKind::Button,
            false,
            true,
        )];
        assert_eq!(
            fm.step(&single, FocusScope::Main, true)
                .unwrap()
                .target
                .action,
            OutpostAction::FetchManifest
        );
        assert_eq!(
            fm.step(&single, FocusScope::Main, false)
                .unwrap()
                .target
                .action,
            OutpostAction::FetchManifest
        );
    }

    #[test]
    fn disabled_opener_falls_back_on_dialog_exit() {
        let main_after = vec![
            entry(
                0,
                FocusScope::Main,
                OutpostAction::OpenCreateInstallModal,
                0,
                FocusKind::Button,
                true, // now disabled
                true,
            ),
            entry(
                1,
                FocusScope::Main,
                OutpostAction::FetchManifest,
                0,
                FocusKind::Button,
                false,
                true,
            ),
        ];
        let mut fm = FocusManager {
            current: Some(FocusTarget {
                scope: FocusScope::Main,
                action: OutpostAction::OpenCreateInstallModal,
                occurrence: 0,
            }),
            ..Default::default()
        };
        fm.enter_dialog(
            FocusScope::CreateModal,
            Some(OutpostAction::CloseCreateInstallModal),
        );
        fm.exit_dialog(&main_after);
        assert_eq!(
            fm.current.as_ref().unwrap().action,
            OutpostAction::FetchManifest
        );
    }

    #[test]
    fn scroll_adjustment_handles_above_below_inside_and_uncomputed_layout() {
        // Uncomputed layout returns None
        assert_eq!(
            compute_scroll_adjustment(100.0, 0.0, 0.0, 0.0, 0.0, 24.0),
            None
        );
        // Viewport top=100, bottom=500 (center=300, h=400); margin=24 -> safe [124, 476]
        // Element inside safe band [200, 240] -> no scroll
        assert_eq!(
            compute_scroll_adjustment(50.0, 300.0, 400.0, 220.0, 40.0, 24.0),
            None
        );
        // Element above safe band [80, 120] -> scroll up by 44px
        assert_eq!(
            compute_scroll_adjustment(100.0, 300.0, 400.0, 100.0, 40.0, 24.0),
            Some(56.0)
        );
        // Element above clamped at 0.0
        assert_eq!(
            compute_scroll_adjustment(10.0, 300.0, 400.0, 100.0, 40.0, 24.0),
            Some(0.0)
        );
        // Element below safe band [480, 520] -> scroll down by 44px
        assert_eq!(
            compute_scroll_adjustment(100.0, 300.0, 400.0, 500.0, 40.0, 24.0),
            Some(144.0)
        );
    }
}
