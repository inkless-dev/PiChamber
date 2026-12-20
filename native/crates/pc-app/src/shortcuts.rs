//! App-wide keyboard shortcuts (`useKeyboardShortcuts.ts`): GPUI keystrokes in the DOM's
//! terms for `pc_settings::shortcuts`, and the actions the native client has so far.
//! Escape twice within 3 s stops the running turn, or a running shell command first.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use gpui_kit::{Context, Keystroke, Window};
use pc_settings::shortcuts::{
    KeyEvent, Platform, SWITCH_CONTEXT_SURFACE, effective_combo, effective_prefix, event_matches,
    event_matches_prefix,
};

use crate::shell::Shell;

/// `armAbortPrompt(3000)`.
const ABORT_WINDOW: Duration = Duration::from_millis(3000);

/// GPUI's key names as `event.key` reports them.
fn dom_key(ks: &Keystroke) -> String {
    let named = match ks.key.as_str() {
        "escape" => "Escape",
        "enter" => "Enter",
        "tab" => "Tab",
        "space" => " ",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "home" => "Home",
        "end" => "End",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    // The typed character, as the DOM gives it (Shift+, is "<").
    ks.key_char
        .clone()
        .filter(|c| !c.is_empty() && !ks.modifiers.control && !ks.modifiers.platform)
        .unwrap_or_else(|| ks.key.clone())
}

/// A keystroke as the DOM's `KeyboardEvent` (`key`, `code`, modifiers).
pub fn key_event(ks: &Keystroke) -> KeyEvent {
    let key = dom_key(ks);
    let code = match ks.key.chars().collect::<Vec<_>>().as_slice() {
        [c] if c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
        [c] if c.is_ascii_digit() => format!("Digit{c}"),
        _ => String::new(),
    };
    KeyEvent {
        key,
        code,
        meta: ks.modifiers.platform,
        ctrl: ks.modifiers.control,
        shift: ks.modifiers.shift,
        alt: ks.modifiers.alt,
    }
}

/// Whether the keystroke is the action's shortcut, under the user's overrides.
pub fn matches(ks: &Keystroke, action: &str, overrides: &BTreeMap<String, String>) -> bool {
    event_matches(
        &key_event(ks),
        &effective_combo(action, overrides),
        Platform::current(),
    )
}

/// `switch_context_surface`: the prefix held with a digit, as the rail index (1 is the first,
/// 0 the tenth).
fn surface_digit(ks: &Keystroke, overrides: &BTreeMap<String, String>) -> Option<usize> {
    let digit = ks
        .key
        .parse::<usize>()
        .ok()
        .filter(|d| *d <= 9 && ks.key.len() == 1)?;
    let prefix = effective_prefix(SWITCH_CONTEXT_SURFACE, overrides);
    event_matches_prefix(&key_event(ks), &prefix, None, Platform::current())
        .then(|| if digit == 0 { 9 } else { digit - 1 })
}

/// Double-Escape abort: armed by the first press, spent by the second.
#[derive(Default)]
pub struct AbortPrimer {
    until: Option<Instant>,
}

impl AbortPrimer {
    /// An Escape with a stoppable run: `true` when this press should stop it.
    pub fn press(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|until| now < until) {
            self.until = None;
            return true;
        }
        self.until = Some(now + ABORT_WINDOW);
        false
    }

    pub fn reset(&mut self) {
        self.until = None;
    }
}

impl Shell {
    /// The overrides from UI settings (`shortcutOverrides`).
    fn shortcut_overrides(&self) -> BTreeMap<String, String> {
        self.live
            .as_ref()
            .map(|l| l.shortcut_overrides.clone())
            .unwrap_or_default()
    }

    /// `focusChatInput`.
    fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |state, cx| state.focus(window, cx));
    }

    /// A dialog is up (React: settings, palette, help or the switcher; here the delete
    /// confirmation and the branch checkout).
    fn overlay_open(&self) -> bool {
        self.delete_confirm.is_some()
            || self.draft_ui.checkout.is_some()
            || self.add_server.is_some()
    }

    /// Any menu, picker or dialog Escape closes first.
    pub fn anything_open(&self) -> bool {
        self.overlay_open()
            || self.draft_ui.folder_open
            || self.draft_ui.branch_open
            || self.draft_ui.chips.picker.is_some()
            || self.controls.open != crate::model_controls::Open::None
            || self.autocomplete.open().is_some()
            || self.attachments.menu_open
            || self.tasks_ui.open
            || self.renaming.is_some()
            || self.servers.open
            || self.git_panel.menu.is_some()
            || self.history.is_some()
            || self.stashes.is_some()
            || self.files_panel.confirm_close.is_some()
            || self.files_menu.is_some()
            || self.files_dialog.is_some()
    }

    /// `handleKeyDown`: a global shortcut; `true` when one took the key.
    pub fn shortcut_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if ks.key == "escape" {
            return false;
        }
        let overrides = self.shortcut_overrides();
        let is = |action: &str| matches(ks, action, &overrides);
        if is("new_chat") {
            self.new_session(cx);
        } else if is("toggle_sidebar") {
            self.toggle_sidebar(cx);
        } else if is("focus_input") {
            self.focus_composer(window, cx);
        } else if is("open_model_selector") {
            if self.overlay_open() {
                return false;
            }
            self.toggle_controls(crate::model_controls::Open::Model, window, cx);
        } else if is("cycle_thinking_variant") {
            if self.overlay_open() {
                return false;
            }
            return self.cycle_thinking(cx);
        } else if is("open_right_sidebar") {
            return self.open_panel(window, cx);
        } else if is("toggle_terminal") {
            let Some(folder) = self.panel_folder() else {
                return false;
            };
            let _ = folder;
            self.rail_click(crate::context_panel::Surface::Terminal, window, cx);
        } else if let Some(n) = surface_digit(ks, &overrides) {
            return self.switch_surface(n, window, cx);
        } else if is("cycle_session_folder") {
            return self.cycle_session_folder(cx);
        } else if is("cycle_draft_folder") {
            return self.cycle_draft_folder(cx);
        } else if is("cycle_favorite_model_forward") || is("cycle_favorite_model_backward") {
            if self.overlay_open() {
                return false;
            }
            return self.cycle_favorite(is("cycle_favorite_model_forward"), cx);
        } else {
            return false;
        }
        true
    }

    /// `handleEscapeKeyDownCapture`, past the menus: with a run or shell command going, the
    /// first Escape arms and the second within 3 s stops it.
    pub fn escape_abort(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.selected_session() else {
            self.abort_primer.reset();
            return;
        };
        let bash = self.live.as_ref().is_some_and(|l| l.bash_running(&session));
        let busy = self.lifecycle().is_some_and(|l| pc_sync::can_abort(&l));
        if !bash && !busy {
            self.abort_primer.reset();
            return;
        }
        if !self.abort_primer.press(Instant::now()) {
            return;
        }
        if bash {
            if let Some(live) = self.live.as_mut() {
                live.abort_bash(&session);
            }
            cx.notify();
        } else {
            self.abort(cx);
        }
    }

    /// `cycleComposerThinking(1)`: the next level after the current one, wrapping through
    /// Default; nothing when the model has no thinking control.
    fn cycle_thinking(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.composer_key() else {
            return false;
        };
        let Some(view) = self.controls_view(cx) else {
            return false;
        };
        let Some(next) = crate::selection::cycle_thinking(&view.levels, view.thinking.as_ref())
        else {
            return false;
        };
        self.controls.choices.choose_thinking(&session, next);
        cx.notify();
        true
    }

    /// Ctrl+] / Ctrl+[: the next or previous favourite becomes the model, and a recent.
    fn cycle_favorite(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.composer_key() else {
            return false;
        };
        let current = self.controls_view(cx).and_then(|v| v.model);
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let Some(next) =
            crate::model_lists::cycle_favorite(&live.favorite_models, current.as_ref(), forward)
        else {
            return false;
        };
        let recent = crate::model_lists::add_recent(&live.recent_models, &next);
        let favorites = live.favorite_models.clone();
        live.save_model_lists(favorites, recent);
        self.controls.choices.choose_model(&session, next);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).expect("keystroke")
    }

    #[test]
    fn keystrokes_read_as_the_dom_reports_them() {
        let e = key_event(&ks("ctrl-n"));
        assert_eq!(
            (e.key.as_str(), e.ctrl, e.code.as_str()),
            ("n", true, "KeyN")
        );
        assert_eq!(key_event(&ks("escape")).key, "Escape");
        assert_eq!(key_event(&ks("up")).key, "ArrowUp");
        assert_eq!(key_event(&ks("ctrl-shift-m")).key, "m");
    }

    #[test]
    fn default_bindings_match() {
        let none = BTreeMap::new();
        if Platform::current().mac {
            assert!(matches(&ks("cmd-n"), "new_chat", &none));
        } else {
            assert!(matches(&ks("ctrl-n"), "new_chat", &none));
            assert!(matches(&ks("ctrl-alt-l"), "toggle_sidebar", &none));
            assert!(matches(&ks("ctrl-shift-m"), "open_model_selector", &none));
            assert!(!matches(&ks("ctrl-m"), "open_model_selector", &none));
            assert!(matches(&ks("ctrl-shift-f"), "cycle_session_folder", &none));
            assert!(matches(&ks("ctrl-shift-d"), "cycle_draft_folder", &none));
            assert!(matches(
                &ks("ctrl-]"),
                "cycle_favorite_model_forward",
                &none
            ));
            assert!(matches(
                &ks("ctrl-["),
                "cycle_favorite_model_backward",
                &none
            ));
        }
        let custom = BTreeMap::from([("new_chat".to_string(), "mod+shift+k".to_string())]);
        assert!(!matches(&ks("ctrl-n"), "new_chat", &custom));
    }

    #[test]
    fn escape_twice_within_three_seconds_stops() {
        let mut p = AbortPrimer::default();
        let t = Instant::now();
        assert!(!p.press(t));
        assert!(p.press(t + Duration::from_millis(500)));
        assert!(!p.press(t + Duration::from_millis(600)));
        assert!(!p.press(t + Duration::from_millis(3700)));
    }
}
