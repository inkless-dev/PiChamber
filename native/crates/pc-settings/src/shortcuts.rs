//! Keyboard shortcuts: the binding table, React's combo string format,
//! override resolution, conflict detection and the capture/save flow of the
//! shortcut editor. Port of `packages/ui/src/lib/shortcuts.ts` and the
//! logic of `components/sections/pichamber/KeyboardShortcutsSettings.tsx`.
//!
//! Combo strings are lower-case, `+`-separated, modifiers first in the order
//! `mod`, `ctrl`, `shift`, `alt`, then one key token: `mod+shift+f`,
//! `mod+comma`, `ctrl+]`, `escape`. `mod` is the platform primary key
//! (Cmd on macOS desktop, Ctrl elsewhere). [`UNASSIGNED_SHORTCUT`] marks a
//! binding the user cleared.

use std::collections::{BTreeMap, BTreeSet};

pub const UNASSIGNED_SHORTCUT: &str = "__unassigned__";

/// What `isMacOS()` and `isDesktopShell()` answer in React. Display labels
/// and the `mod` key depend on it. The native client is always a desktop
/// shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    pub mac: bool,
    pub desktop_shell: bool,
}

impl Platform {
    pub const DESKTOP_LINUX: Platform = Platform {
        mac: false,
        desktop_shell: true,
    };
    pub const DESKTOP_MAC: Platform = Platform {
        mac: true,
        desktop_shell: true,
    };

    /// The platform this binary runs on, as a desktop shell.
    pub fn current() -> Platform {
        Platform {
            mac: cfg!(target_os = "macos"),
            desktop_shell: true,
        }
    }

    fn mac_symbols(self) -> bool {
        self.mac && self.desktop_shell
    }
}

/// One bindable action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutAction {
    pub id: &'static str,
    pub default_combo: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// Only customisable actions appear in the editor.
    pub customizable: bool,
}

const fn action(
    id: &'static str,
    default_combo: &'static str,
    label: &'static str,
    description: &'static str,
    customizable: bool,
) -> ShortcutAction {
    ShortcutAction {
        id,
        default_combo,
        label,
        description,
        customizable,
    }
}

/// `SHORTCUT_ACTIONS`, in React's order.
pub const SHORTCUT_ACTIONS: &[ShortcutAction] = &[
    action(
        "open_command_palette",
        "mod+p",
        "Open command palette",
        "Open the command palette",
        true,
    ),
    action(
        "focus_input",
        "mod+i",
        "Focus input",
        "Focus the chat input field",
        true,
    ),
    action(
        "open_settings",
        "mod+comma",
        "Open settings",
        "Open the settings panel",
        true,
    ),
    action(
        "toggle_terminal",
        "mod+j",
        "Toggle terminal dock",
        "Toggle the bottom terminal dock",
        true,
    ),
    action(
        "add_selection_to_chat",
        "mod+l",
        "Add selection to chat",
        "Add the selected text to the chat input",
        true,
    ),
    action(
        "toggle_sidebar",
        "mod+alt+l",
        "Toggle sidebar",
        "Toggle the session sidebar",
        true,
    ),
    action(
        "open_timeline_dialog",
        "mod+t",
        "Open conversation timeline",
        "Search and navigate within current conversation",
        true,
    ),
    action(
        "open_right_sidebar",
        "mod+b",
        "Open right sidebar",
        "Open the right sidebar",
        true,
    ),
    action(
        "cycle_session_folder",
        "mod+shift+f",
        "Cycle session folder",
        "Switch to the next session folder",
        true,
    ),
    action(
        "cycle_draft_folder",
        "mod+shift+d",
        "Cycle draft folder",
        "Change the folder for the new session draft",
        true,
    ),
    action(
        "switch_context_surface",
        "mod",
        "Switch context panel surface",
        "Hold the modifier and press a number to open or close the matching rail icon",
        true,
    ),
    action(
        "new_chat",
        "mod+n",
        "New session",
        "Start a new session",
        true,
    ),
    action(
        "new_mini_chat",
        "mod+alt+n",
        "New Mini Chat window",
        "Open a new Mini Chat draft window",
        true,
    ),
    action(
        "submit_message",
        "mod+enter",
        "Submit message",
        "Submit the current message",
        false,
    ),
    action(
        "clear_input",
        "escape",
        "Clear input",
        "Clear the input field",
        false,
    ),
    action(
        "open_help",
        "mod+.",
        "Open keyboard shortcuts",
        "Show the keyboard shortcuts help",
        true,
    ),
    action(
        "toggle_services_menu",
        "mod+shift+s",
        "Toggle services menu",
        "Open or close the services menu",
        true,
    ),
    action(
        "cycle_theme",
        "mod+/",
        "Cycle theme",
        "Cycle between light, dark, and system theme",
        true,
    ),
    action(
        "open_model_selector",
        "mod+shift+m",
        "Open model selector",
        "Open model selector while in chat",
        true,
    ),
    action(
        "cycle_thinking_variant",
        "mod+shift+t",
        "Cycle thinking",
        "Cycle thinking while in chat",
        false,
    ),
    action(
        "cycle_favorite_model_forward",
        "ctrl+]",
        "Cycle favorite model forward",
        "Cycle forward through starred models without opening the picker",
        true,
    ),
    action(
        "cycle_favorite_model_backward",
        "ctrl+[",
        "Cycle favorite model backward",
        "Cycle backward through starred models without opening the picker",
        true,
    ),
    action(
        "abort_run",
        "escape",
        "Abort active run",
        "Abort the currently running task (double press)",
        false,
    ),
];

/// The chord-style action whose combo is a prefix before a digit.
pub const SWITCH_CONTEXT_SURFACE: &str = "switch_context_surface";

pub fn shortcut_action(id: &str) -> Option<&'static ShortcutAction> {
    SHORTCUT_ACTIONS.iter().find(|a| a.id == id)
}

pub fn customizable_actions() -> impl Iterator<Item = &'static ShortcutAction> {
    SHORTCUT_ACTIONS.iter().filter(|a| a.customizable)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Modifier {
    Mod,
    Ctrl,
    Shift,
    Alt,
}

/// `MODIFIER_PRIORITY`.
const MODIFIER_ORDER: [Modifier; 4] = [
    Modifier::Mod,
    Modifier::Ctrl,
    Modifier::Shift,
    Modifier::Alt,
];

fn modifier_of(part: &str) -> Option<Modifier> {
    match part {
        "mod" | "meta" | "cmd" | "command" => Some(Modifier::Mod),
        "shift" => Some(Modifier::Shift),
        "alt" | "option" => Some(Modifier::Alt),
        "ctrl" => Some(Modifier::Ctrl),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Parsed {
    modifiers: BTreeSet<Modifier>,
    key: String,
}

fn is_unassigned(combo: &str) -> bool {
    combo.trim().to_lowercase() == UNASSIGNED_SHORTCUT
}

/// `normalizeCombo`.
pub fn normalize_combo(combo: &str) -> String {
    if is_unassigned(combo) {
        return UNASSIGNED_SHORTCUT.to_owned();
    }
    let mut modifiers = BTreeSet::new();
    let mut key = String::new();
    for raw in combo.to_lowercase().trim().split('+') {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let part = match raw {
            "," => "comma",
            "." => "period",
            other => other,
        };
        match modifier_of(part) {
            Some(m) => {
                modifiers.insert(m);
            }
            None => key = part.to_owned(),
        }
    }
    let mut parts: Vec<&str> = MODIFIER_ORDER
        .iter()
        .filter(|m| modifiers.contains(m))
        .map(|m| match m {
            Modifier::Mod => "mod",
            Modifier::Ctrl => "ctrl",
            Modifier::Shift => "shift",
            Modifier::Alt => "alt",
        })
        .collect();
    if !key.is_empty() {
        parts.push(&key);
    }
    parts.join("+")
}

fn parse(combo: &str) -> Parsed {
    if is_unassigned(combo) {
        return Parsed {
            modifiers: BTreeSet::new(),
            key: UNASSIGNED_SHORTCUT.to_owned(),
        };
    }
    let normalized = normalize_combo(combo);
    let mut modifiers = BTreeSet::new();
    let mut key = String::new();
    for part in normalized.split('+') {
        match modifier_of(part) {
            Some(m) => {
                modifiers.insert(m);
            }
            None => key = part.to_owned(),
        }
    }
    Parsed { modifiers, key }
}

fn is_valid_combo(combo: &str) -> bool {
    is_unassigned(combo) || !parse(combo).key.trim().is_empty()
}

/// `keyToShortcutToken`: an `event.key` as a combo key token.
pub fn key_to_shortcut_token(key: &str) -> String {
    let lowered = key.to_lowercase();
    match lowered.as_str() {
        "," => return "comma".into(),
        "." => return "period".into(),
        " " => return "space".into(),
        "esc" => return "escape".into(),
        "+" => return "plus".into(),
        "-" | "_" => return "minus".into(),
        _ => {}
    }
    let base = match lowered.as_str() {
        "{" => "[",
        "}" => "]",
        ":" => ";",
        "\"" => "'",
        "<" => ",",
        ">" => ".",
        "?" => "/",
        "|" => "\\",
        "~" => "`",
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        ")" => "0",
        other => other,
    };
    base.to_owned()
}

fn key_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "comma" => ",",
        "period" => ".",
        "enter" => "Enter",
        "escape" => "Esc",
        "tab" => "Tab",
        "space" => "Space",
        "backspace" => "⌫",
        "delete" => "⌦",
        "arrowup" => "↑",
        "arrowdown" => "↓",
        "arrowleft" => "←",
        "arrowright" => "→",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Page Up",
        "pagedown" => "Page Down",
        _ => return None,
    })
}

fn modifier_label(modifier: Modifier, platform: Platform) -> &'static str {
    let symbols = platform.mac_symbols();
    match (modifier, symbols) {
        (Modifier::Mod, true) => "⌘",
        (Modifier::Mod, false) => "Ctrl",
        (Modifier::Ctrl, true) => "⌃",
        (Modifier::Ctrl, false) => "Ctrl",
        (Modifier::Shift, true) => "⇧",
        (Modifier::Shift, false) => "Shift",
        (Modifier::Alt, true) => "⌥",
        (Modifier::Alt, false) => "Alt",
    }
}

/// `formatShortcutForDisplay`.
pub fn format_for_display(combo: &str, platform: Platform) -> String {
    if is_unassigned(combo) {
        return "Unassigned".into();
    }
    let parsed = parse(combo);
    if parsed.key.is_empty() && parsed.modifiers.is_empty() {
        return "Unassigned".into();
    }
    let mut parts: Vec<String> = MODIFIER_ORDER
        .iter()
        .filter(|m| parsed.modifiers.contains(m))
        .map(|m| modifier_label(*m, platform).to_owned())
        .collect();
    if !parsed.key.is_empty() {
        let lowered = parsed.key.to_lowercase();
        parts.push(key_label(&lowered).map_or_else(|| parsed.key.to_uppercase(), str::to_owned));
    }
    parts.join(" + ")
}

/// `getModifierLabel`.
pub fn modifier_display_label(platform: Platform) -> &'static str {
    if platform.mac_symbols() {
        "⌘"
    } else {
        "Ctrl"
    }
}

/// `getEffectiveShortcutCombo`. `""` for an unknown action or a cleared one
/// whose override is spelled `__unassigned__` in a different case; an invalid
/// override falls back to the default.
pub fn effective_combo(action_id: &str, overrides: &BTreeMap<String, String>) -> String {
    let Some(action) = shortcut_action(action_id) else {
        return String::new();
    };
    if let Some(over) = overrides.get(action_id) {
        if over.trim().to_lowercase() == UNASSIGNED_SHORTCUT {
            return String::new();
        }
        let normalized = normalize_combo(over);
        if normalized == UNASSIGNED_SHORTCUT {
            return normalized;
        }
        if is_valid_combo(&normalized) {
            return normalized;
        }
    }
    action.default_combo.to_owned()
}

/// `getEffectiveShortcutPrefix`: like [`effective_combo`], but a
/// modifier-only override (the bare `mod` prefix) is honoured.
pub fn effective_prefix(action_id: &str, overrides: &BTreeMap<String, String>) -> String {
    let Some(action) = shortcut_action(action_id) else {
        return String::new();
    };
    if let Some(over) = overrides.get(action_id)
        && !over.trim().is_empty()
    {
        let normalized = normalize_combo(over);
        if normalized == UNASSIGNED_SHORTCUT {
            return normalized;
        }
        if !normalized.is_empty() {
            let parsed = parse(&normalized);
            if !parsed.modifiers.is_empty() || !parsed.key.is_empty() {
                return normalized;
            }
        }
    }
    action.default_combo.to_owned()
}

/// `isRiskyBrowserShortcut`: a plain `mod+<letter>` a browser also binds.
pub fn is_risky_browser_shortcut(combo: &str) -> bool {
    if is_unassigned(combo) {
        return false;
    }
    let parsed = parse(combo);
    if !parsed.modifiers.contains(&Modifier::Mod) {
        return false;
    }
    matches!(
        parsed.key.to_lowercase().as_str(),
        "w" | "t" | "r" | "p" | "s" | "f" | "l" | "n"
    ) && !parsed.modifiers.contains(&Modifier::Shift)
        && !parsed.modifiers.contains(&Modifier::Alt)
}

/// A key press, as the DOM reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyEvent {
    /// `event.key`.
    pub key: String,
    /// `event.code` (`KeyA`, `Digit1`); only read while Alt is held.
    pub code: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

fn modifiers_match(event: &KeyEvent, parsed: &Parsed, platform: Platform) -> bool {
    let expect_mod = parsed.modifiers.contains(&Modifier::Mod);
    let expect_shift = parsed.modifiers.contains(&Modifier::Shift);
    let expect_alt = parsed.modifiers.contains(&Modifier::Alt);
    let expect_ctrl = parsed.modifiers.contains(&Modifier::Ctrl);
    let desktop_mac = platform.mac && platform.desktop_shell;
    let mod_matches = if desktop_mac {
        event.meta
    } else if platform.mac {
        event.meta || event.ctrl
    } else {
        event.ctrl
    };
    if expect_mod && !mod_matches {
        return false;
    }
    if !expect_mod && event.meta {
        return false;
    }
    if expect_shift != event.shift || expect_alt != event.alt {
        return false;
    }
    if expect_ctrl {
        return event.ctrl;
    }
    let ctrl_used_as_mod = expect_mod && !desktop_mac && event.ctrl;
    !event.ctrl || ctrl_used_as_mod
}

/// `eventMatchesShortcut`.
pub fn event_matches(event: &KeyEvent, combo: &str, platform: Platform) -> bool {
    if is_unassigned(combo) {
        return false;
    }
    let parsed = parse(combo);
    if !modifiers_match(event, &parsed, platform) {
        return false;
    }
    let mut raw = event.key.clone();
    if event.alt {
        // With Alt held `event.key` is the typed symbol; the physical key wins.
        if let Some(letter) = event.code.strip_prefix("Key").filter(|c| c.len() == 1) {
            raw = letter.to_lowercase();
        } else if let Some(digit) = event.code.strip_prefix("Digit").filter(|c| c.len() == 1) {
            raw = digit.to_owned();
        }
    }
    key_to_shortcut_token(&raw) == key_to_shortcut_token(&parsed.key)
}

/// `eventMatchesShortcutPrefix`: modifiers match, and the prefix's own key
/// (if any) is currently held.
pub fn event_matches_prefix(
    event: &KeyEvent,
    prefix: &str,
    held_keys: Option<&BTreeSet<String>>,
    platform: Platform,
) -> bool {
    if is_unassigned(prefix) {
        return false;
    }
    let parsed = parse(prefix);
    if !modifiers_match(event, &parsed, platform) {
        return false;
    }
    if !parsed.key.is_empty()
        && !held_keys.is_some_and(|held| held.contains(&parsed.key.to_lowercase()))
    {
        return false;
    }
    true
}

fn modifier_aliases(modifier: Modifier, platform: Platform) -> &'static [&'static str] {
    match modifier {
        Modifier::Mod => {
            if platform.mac && platform.desktop_shell {
                &["meta"]
            } else if platform.mac {
                &["meta", "control"]
            } else {
                &["control"]
            }
        }
        Modifier::Shift => &["shift"],
        Modifier::Alt => &["alt"],
        Modifier::Ctrl => &["control"],
    }
}

/// `isShortcutPrefixHeld`: the physical keys that arm a prefix are down.
pub fn is_prefix_held(prefix: &str, held_keys: &BTreeSet<String>, platform: Platform) -> bool {
    if is_unassigned(prefix) {
        return false;
    }
    let parsed = parse(prefix);
    for modifier in &parsed.modifiers {
        if !modifier_aliases(*modifier, platform)
            .iter()
            .any(|a| held_keys.contains(*a))
        {
            return false;
        }
    }
    parsed.key.is_empty() || held_keys.contains(&parsed.key.to_lowercase())
}

// --- the editor ------------------------------------------------------------

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key.to_lowercase().as_str(),
        "shift" | "control" | "alt" | "meta"
    )
}

fn modifier_parts(event: &KeyEvent) -> Vec<&'static str> {
    let mut parts = Vec::new();
    if event.meta || event.ctrl {
        parts.push("mod");
    }
    if event.shift {
        parts.push("shift");
    }
    if event.alt {
        parts.push("alt");
    }
    parts
}

/// `keyboardEventToCombo`: a press while capturing; `None` for a bare
/// modifier.
pub fn capture_combo(event: &KeyEvent) -> Option<String> {
    if is_modifier_key(&event.key) {
        return None;
    }
    let mut parts: Vec<String> = modifier_parts(event)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let token = key_to_shortcut_token(&event.key);
    if token.is_empty() {
        return None;
    }
    parts.push(token);
    Some(normalize_combo(&parts.join("+")))
}

/// `keyboardEventToPrefixCombo`: a bare modifier press is accepted, so the
/// prefix can be just the primary modifier.
pub fn capture_prefix(event: &KeyEvent) -> Option<String> {
    let mut parts: Vec<String> = modifier_parts(event)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if is_modifier_key(&event.key) {
        return (!parts.is_empty()).then(|| normalize_combo(&parts.join("+")));
    }
    let token = key_to_shortcut_token(&event.key);
    if token.is_empty() {
        return None;
    }
    parts.push(token);
    Some(normalize_combo(&parts.join("+")))
}

/// The action whose effective binding equals `combo` (`findConflict`), among
/// the customisable ones other than `action_id`.
pub fn find_conflict(
    action_id: &str,
    combo: &str,
    overrides: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let normalized = normalize_combo(combo);
    customizable_actions()
        .filter(|a| a.id != action_id)
        .find(|a| normalize_combo(&effective_combo(a.id, overrides)) == normalized)
        .map(|a| a.id)
}

/// A conflicting save waiting for the user's overwrite decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOverwrite {
    pub action_id: String,
    pub combo: String,
    pub conflict_action_id: String,
}

/// What a save did.
#[derive(Debug, Clone, PartialEq)]
pub enum SaveOutcome {
    /// Persist these overrides (write the whole map).
    Saved(BTreeMap<String, String>),
    /// Another action holds the combo; show the overwrite question.
    NeedsOverwrite(PendingOverwrite),
    /// There was no captured combo.
    NothingCaptured,
}

/// The editor's transient state: captured drafts, the overwrite question and
/// the messages. The caller owns the persisted overrides and passes them in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortcutEditor {
    drafts: BTreeMap<String, String>,
    pub pending_overwrite: Option<PendingOverwrite>,
    pub error: String,
    pub warning: String,
}

/// Shown when a risky combo is saved.
pub const RISKY_WARNING: &str =
    "This shortcut can conflict with browser defaults. It is still saved.";

impl ShortcutEditor {
    pub fn draft(&self, action_id: &str) -> Option<&str> {
        self.drafts.get(action_id).map(String::as_str)
    }

    /// A press captured for `action_id`.
    pub fn set_draft(&mut self, action_id: &str, combo: String) {
        self.drafts.insert(action_id.to_owned(), combo);
        self.pending_overwrite = None;
        self.error.clear();
    }

    /// Whether Save is enabled: the draft differs from the effective combo.
    pub fn has_draft(&self, action_id: &str, overrides: &BTreeMap<String, String>) -> bool {
        let effective = if action_id == SWITCH_CONTEXT_SURFACE {
            effective_prefix(action_id, overrides)
        } else {
            effective_combo(action_id, overrides)
        };
        self.drafts
            .get(action_id)
            .is_some_and(|d| normalize_combo(d) != normalize_combo(&effective))
    }

    /// `saveCombo` through the Save button.
    pub fn save(&mut self, action_id: &str, overrides: &BTreeMap<String, String>) -> SaveOutcome {
        let Some(draft) = self.drafts.get(action_id).cloned() else {
            self.error = "Capture a shortcut first.".into();
            return SaveOutcome::NothingCaptured;
        };
        self.save_combo(action_id, &draft, overrides)
    }

    pub fn save_combo(
        &mut self,
        action_id: &str,
        combo: &str,
        overrides: &BTreeMap<String, String>,
    ) -> SaveOutcome {
        let normalized = normalize_combo(combo);
        if let Some(conflict) = find_conflict(action_id, &normalized, overrides) {
            let pending = PendingOverwrite {
                action_id: action_id.to_owned(),
                combo: normalized,
                conflict_action_id: conflict.to_owned(),
            };
            self.pending_overwrite = Some(pending.clone());
            self.error.clear();
            return SaveOutcome::NeedsOverwrite(pending);
        }
        let mut next = overrides.clone();
        next.insert(action_id.to_owned(), normalized.clone());
        self.pending_overwrite = None;
        self.error.clear();
        self.warning = if is_risky_browser_shortcut(&normalized) {
            RISKY_WARNING.into()
        } else {
            String::new()
        };
        self.drafts.remove(action_id);
        SaveOutcome::Saved(next)
    }

    /// Overwrite: the other action becomes unassigned.
    pub fn confirm_overwrite(
        &mut self,
        overrides: &BTreeMap<String, String>,
    ) -> Option<BTreeMap<String, String>> {
        let pending = self.pending_overwrite.take()?;
        let mut next = overrides.clone();
        next.insert(
            pending.conflict_action_id.clone(),
            UNASSIGNED_SHORTCUT.to_owned(),
        );
        next.insert(pending.action_id.clone(), pending.combo.clone());
        self.error.clear();
        self.warning = if is_risky_browser_shortcut(&pending.combo) {
            RISKY_WARNING.into()
        } else {
            String::new()
        };
        self.drafts.remove(&pending.action_id);
        Some(next)
    }

    pub fn cancel_overwrite(&mut self) {
        self.pending_overwrite = None;
    }

    /// Reset one action to its default.
    pub fn reset_one(
        &mut self,
        action_id: &str,
        overrides: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut next = overrides.clone();
        next.remove(action_id);
        self.drafts.remove(action_id);
        self.pending_overwrite = None;
        self.error.clear();
        self.warning.clear();
        next
    }

    /// Reset all: empty overrides.
    pub fn reset_all(&mut self) -> BTreeMap<String, String> {
        *self = ShortcutEditor::default();
        BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Platform = Platform::DESKTOP_LINUX;

    fn keydown(key: &str, ctrl: bool, shift: bool) -> KeyEvent {
        KeyEvent {
            key: key.into(),
            ctrl,
            shift,
            ..KeyEvent::default()
        }
    }

    fn held(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|k| (*k).to_owned()).collect()
    }

    fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    // --- shortcuts.test.ts: getEffectiveShortcutPrefix ---------------------

    #[test]
    fn prefix_falls_back_to_the_default_bare_mod() {
        assert_eq!(effective_prefix("switch_context_surface", &map(&[])), "mod");
    }

    #[test]
    fn prefix_honours_modifier_plus_key_overrides() {
        assert_eq!(
            effective_prefix(
                "switch_context_surface",
                &map(&[("switch_context_surface", "mod+p")])
            ),
            "mod+p"
        );
    }

    #[test]
    fn prefix_honours_modifier_only_overrides() {
        assert_eq!(
            effective_prefix(
                "switch_context_surface",
                &map(&[("switch_context_surface", "shift")])
            ),
            "shift"
        );
    }

    #[test]
    fn prefix_returns_unassigned_for_an_explicit_unassignment() {
        let overrides = map(&[("switch_context_surface", UNASSIGNED_SHORTCUT)]);
        assert_eq!(
            effective_prefix("switch_context_surface", &overrides),
            UNASSIGNED_SHORTCUT
        );
    }

    #[test]
    fn prefix_is_empty_for_an_unknown_action() {
        assert_eq!(effective_prefix("does_not_exist", &map(&[])), "");
    }

    // --- shortcuts.test.ts: isShortcutPrefixHeld ----------------------------

    #[test]
    fn held_false_for_unassigned() {
        assert!(!is_prefix_held(UNASSIGNED_SHORTCUT, &held(&["control"]), P));
    }

    #[test]
    fn held_requires_the_primary_key() {
        assert!(!is_prefix_held("mod+p", &held(&["control"]), P));
        assert!(is_prefix_held("mod+p", &held(&["control", "p"]), P));
    }

    #[test]
    fn held_requires_every_modifier() {
        assert!(!is_prefix_held("mod+shift", &held(&["control"]), P));
        assert!(is_prefix_held("mod+shift", &held(&["control", "shift"]), P));
    }

    // --- shortcuts.test.ts: eventMatchesShortcutPrefix ----------------------

    #[test]
    fn prefix_event_matches_bare_mod_with_the_primary_modifier() {
        assert!(event_matches_prefix(
            &keydown("1", true, false),
            "mod",
            None,
            P
        ));
    }

    #[test]
    fn prefix_event_rejects_without_the_primary_modifier() {
        assert!(!event_matches_prefix(
            &keydown("1", false, false),
            "mod",
            None,
            P
        ));
    }

    #[test]
    fn prefix_event_rejects_unexpected_modifiers() {
        assert!(!event_matches_prefix(
            &keydown("1", true, true),
            "mod",
            None,
            P
        ));
    }

    #[test]
    fn prefix_event_requires_the_prefix_key_held() {
        let ev = keydown("1", true, false);
        assert!(!event_matches_prefix(
            &ev,
            "mod+p",
            Some(&held(&["control"])),
            P
        ));
        assert!(event_matches_prefix(
            &ev,
            "mod+p",
            Some(&held(&["control", "p"])),
            P
        ));
    }

    #[test]
    fn prefix_event_false_for_unassigned() {
        assert!(!event_matches_prefix(
            &keydown("1", true, false),
            UNASSIGNED_SHORTCUT,
            None,
            P
        ));
    }

    // --- normalisation, display, matching -----------------------------------

    #[test]
    fn normalize_orders_modifiers_and_maps_aliases() {
        assert_eq!(normalize_combo("Shift+Cmd+F"), "mod+shift+f");
        assert_eq!(
            normalize_combo("alt+ctrl+shift+meta+x"),
            "mod+ctrl+shift+alt+x"
        );
        assert_eq!(normalize_combo("Option+N"), "alt+n");
        assert_eq!(normalize_combo("mod+,"), "mod+comma");
        assert_eq!(normalize_combo("mod+."), "mod+period");
        assert_eq!(normalize_combo(" __UNASSIGNED__ "), UNASSIGNED_SHORTCUT);
        assert_eq!(normalize_combo("mod"), "mod");
        assert_eq!(normalize_combo(""), "");
    }

    #[test]
    fn effective_combo_rules() {
        assert_eq!(effective_combo("new_chat", &map(&[])), "mod+n");
        assert_eq!(
            effective_combo("new_chat", &map(&[("new_chat", "Cmd+Shift+K")])),
            "mod+shift+k"
        );
        assert_eq!(
            effective_combo("new_chat", &map(&[("new_chat", UNASSIGNED_SHORTCUT)])),
            ""
        );
        assert_eq!(
            effective_combo("new_chat", &map(&[("new_chat", "mod")])),
            "mod+n"
        );
        assert_eq!(effective_combo("nope", &map(&[])), "");
    }

    #[test]
    fn display_uses_words_off_mac_and_symbols_on_mac_desktop() {
        assert_eq!(format_for_display("mod+shift+f", P), "Ctrl + Shift + F");
        assert_eq!(format_for_display("mod+comma", P), "Ctrl + ,");
        assert_eq!(format_for_display("escape", P), "Esc");
        assert_eq!(
            format_for_display("mod+shift+f", Platform::DESKTOP_MAC),
            "⌘ + ⇧ + F"
        );
        assert_eq!(format_for_display(UNASSIGNED_SHORTCUT, P), "Unassigned");
        assert_eq!(format_for_display("", P), "Unassigned");
        assert_eq!(format_for_display("mod", P), "Ctrl");
        assert_eq!(format_for_display("arrowup", P), "↑");
    }

    #[test]
    fn risky_shortcuts_are_plain_mod_letters() {
        assert!(is_risky_browser_shortcut("mod+w"));
        assert!(!is_risky_browser_shortcut("mod+shift+w"));
        assert!(!is_risky_browser_shortcut("mod+alt+n"));
        assert!(!is_risky_browser_shortcut("mod+j"));
        assert!(!is_risky_browser_shortcut(UNASSIGNED_SHORTCUT));
    }

    #[test]
    fn event_matching_handles_symbols_and_alt_codes() {
        assert!(event_matches(&keydown("p", true, false), "mod+p", P));
        assert!(event_matches(&keydown(",", true, false), "mod+comma", P));
        assert!(event_matches(&keydown("?", true, true), "mod+shift+/", P));
        assert!(!event_matches(&keydown("p", false, false), "mod+p", P));
        let alt = KeyEvent {
            key: "¬".into(),
            code: "KeyL".into(),
            ctrl: true,
            alt: true,
            ..KeyEvent::default()
        };
        assert!(event_matches(&alt, "mod+alt+l", P));
        // On macOS desktop `mod` is Cmd only.
        let mac_ctrl = keydown("p", true, false);
        assert!(!event_matches(&mac_ctrl, "mod+p", Platform::DESKTOP_MAC));
        let mac_cmd = KeyEvent {
            key: "p".into(),
            meta: true,
            ..KeyEvent::default()
        };
        assert!(event_matches(&mac_cmd, "mod+p", Platform::DESKTOP_MAC));
    }

    #[test]
    fn capture_turns_events_into_combos() {
        assert_eq!(
            capture_combo(&keydown("F", true, true)).as_deref(),
            Some("mod+shift+f")
        );
        assert_eq!(capture_combo(&keydown("Shift", false, true)), None);
        assert_eq!(
            capture_combo(&keydown(",", true, false)).as_deref(),
            Some("mod+comma")
        );
        assert_eq!(
            capture_prefix(&keydown("Control", true, false)).as_deref(),
            Some("mod")
        );
        assert_eq!(capture_prefix(&keydown("Shift", false, false)), None);
        assert_eq!(
            capture_prefix(&keydown("p", true, false)).as_deref(),
            Some("mod+p")
        );
    }

    // --- the editor ----------------------------------------------------------

    #[test]
    fn default_bindings_have_no_conflicts_between_customizable_actions() {
        let mut seen = BTreeMap::new();
        for action in customizable_actions() {
            let combo = normalize_combo(&effective_combo(action.id, &map(&[])));
            if let Some(other) = seen.insert(combo.clone(), action.id) {
                panic!("{other} and {} both use {combo}", action.id);
            }
        }
    }

    #[test]
    fn saving_a_free_combo_writes_the_whole_map() {
        let mut editor = ShortcutEditor::default();
        editor.set_draft("new_chat", "Cmd+K".into());
        assert!(editor.has_draft("new_chat", &map(&[])));
        let SaveOutcome::Saved(next) = editor.save("new_chat", &map(&[])) else {
            panic!("expected a save");
        };
        assert_eq!(next, map(&[("new_chat", "mod+k")]));
        assert!(editor.draft("new_chat").is_none());
        assert_eq!(editor.warning, "");
    }

    #[test]
    fn saving_a_risky_combo_saves_with_a_warning() {
        let mut editor = ShortcutEditor::default();
        let outcome = editor.save_combo("new_chat", "mod+w", &map(&[]));
        assert!(matches!(outcome, SaveOutcome::Saved(_)));
        assert_eq!(editor.warning, RISKY_WARNING);
    }

    #[test]
    fn saving_without_a_capture_reports_it() {
        let mut editor = ShortcutEditor::default();
        assert_eq!(
            editor.save("new_chat", &map(&[])),
            SaveOutcome::NothingCaptured
        );
        assert_eq!(editor.error, "Capture a shortcut first.");
    }

    #[test]
    fn a_conflict_asks_before_overwriting_and_unassigns_the_other_action() {
        let mut editor = ShortcutEditor::default();
        let outcome = editor.save_combo("new_chat", "mod+p", &map(&[]));
        let SaveOutcome::NeedsOverwrite(pending) = outcome else {
            panic!("expected a conflict");
        };
        assert_eq!(pending.conflict_action_id, "open_command_palette");
        let next = editor.confirm_overwrite(&map(&[])).unwrap();
        assert_eq!(
            next,
            map(&[
                ("new_chat", "mod+p"),
                ("open_command_palette", UNASSIGNED_SHORTCUT)
            ])
        );
        // The unassigned action now resolves to no binding and cannot conflict.
        assert_eq!(effective_combo("open_command_palette", &next), "");
        assert!(editor.pending_overwrite.is_none());
    }

    #[test]
    fn cancelling_an_overwrite_changes_nothing() {
        let mut editor = ShortcutEditor::default();
        editor.save_combo("new_chat", "mod+p", &map(&[]));
        editor.cancel_overwrite();
        assert!(editor.confirm_overwrite(&map(&[])).is_none());
    }

    #[test]
    fn reset_removes_one_or_all_overrides() {
        let mut editor = ShortcutEditor::default();
        let start = map(&[("new_chat", "mod+k"), ("focus_input", "mod+u")]);
        assert_eq!(
            editor.reset_one("new_chat", &start),
            map(&[("focus_input", "mod+u")])
        );
        assert_eq!(editor.reset_all(), map(&[]));
    }

    #[test]
    fn conflict_detection_uses_effective_bindings() {
        // `focus_input` moved to mod+u frees mod+i for another action.
        let overrides = map(&[("focus_input", "mod+u")]);
        assert_eq!(find_conflict("new_chat", "mod+i", &overrides), None);
        assert_eq!(
            find_conflict("new_chat", "mod+u", &overrides),
            Some("focus_input")
        );
        assert_eq!(find_conflict("focus_input", "mod+u", &overrides), None);
    }
}
