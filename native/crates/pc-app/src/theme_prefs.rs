//! Which theme the window draws (`ThemeSystemContext.tsx`): light, dark or the system's
//! choice, each with its own theme id, from the UI settings (`pichamber:settings-synced`), with
//! the server's custom themes (`GET /api/pi/themes`) alongside the built-ins.
//!
//! React also keeps the choice in `localStorage` and writes it (with splash colours) back to
//! the settings; native has no theme picker yet, so it only reads. `--theme` overrides it all.

use pc_protocol::server::UiSettings;
use pc_theme::{DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, Theme, ThemeRegistry, Variant};

/// `ThemeMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
    System,
}

/// `ThemePreferences`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub mode: Mode,
    pub light: String,
    pub dark: String,
}

impl Default for Prefs {
    /// `buildInitialPreferences` with nothing stored: the system's choice, default themes.
    fn default() -> Self {
        Self {
            mode: Mode::System,
            light: DEFAULT_LIGHT_THEME_ID.into(),
            dark: DEFAULT_DARK_THEME_ID.into(),
        }
    }
}

impl Prefs {
    /// `handleSettingsSynced`: what the settings say, on top of `self`.
    pub fn synced(&self, settings: &UiSettings) -> Self {
        let mode = match settings.get_bool("useSystemTheme") {
            Some(true) => Mode::System,
            Some(false) => match settings.get_str("themeVariant") {
                Some("dark") => Mode::Dark,
                Some("light") => Mode::Light,
                _ => self.mode,
            },
            None => self.mode,
        };
        let id = |key: &str, previous: &str| {
            settings
                .get_str(key)
                .filter(|s| !s.is_empty())
                .map_or_else(|| previous.to_string(), |s| s.trim().to_string())
        };
        Self {
            mode,
            light: id("lightThemeId", &self.light),
            dark: id("darkThemeId", &self.dark),
        }
    }

    /// `currentTheme`: the mode's theme (`ensureThemeById`), the system's variant in system mode.
    pub fn resolve<'a>(&self, themes: &'a ThemeRegistry, system_dark: bool) -> &'a Theme {
        let dark = match self.mode {
            Mode::Dark => true,
            Mode::Light => false,
            Mode::System => system_dark,
        };
        if dark {
            themes.ensure(&self.dark, Variant::Dark)
        } else {
            themes.ensure(&self.light, Variant::Light)
        }
    }
}

/// The `themes` of `GET /api/pi/themes` as JSON documents (invalid ones are skipped later).
pub fn custom_theme_documents(body: &serde_json::Value) -> Vec<String> {
    body.get("themes")
        .and_then(serde_json::Value::as_array)
        .map(|list| list.iter().map(serde_json::Value::to_string).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(v: serde_json::Value) -> UiSettings {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn settings_pick_the_mode_and_ids() {
        let base = Prefs::default();
        let p = base.synced(&settings(json!({
            "useSystemTheme": false, "themeVariant": "light", "lightThemeId": " github-light "
        })));
        assert_eq!(p.mode, Mode::Light);
        assert_eq!(p.light, "github-light");
        assert_eq!(p.dark, DEFAULT_DARK_THEME_ID);
        assert_eq!(
            p.synced(&settings(json!({ "useSystemTheme": true }))).mode,
            Mode::System
        );
        // No variant: the mode stays.
        assert_eq!(
            p.synced(&settings(json!({ "useSystemTheme": false }))).mode,
            Mode::Light
        );
    }

    #[test]
    fn system_mode_follows_the_window() {
        let themes = ThemeRegistry::new();
        let p = Prefs::default();
        assert_eq!(p.resolve(&themes, true).metadata.id, DEFAULT_DARK_THEME_ID);
        assert_eq!(
            p.resolve(&themes, false).metadata.id,
            DEFAULT_LIGHT_THEME_ID
        );
        // A light id in the dark slot falls back to a dark theme.
        let odd = Prefs {
            mode: Mode::Dark,
            dark: DEFAULT_LIGHT_THEME_ID.into(),
            ..Prefs::default()
        };
        assert_eq!(odd.resolve(&themes, false).metadata.variant, Variant::Dark);
    }
}
