//! Built-in themes (port of `themes/index.ts` + `themes/presets.ts`) and a
//! registry that layers user themes over them like `ThemeSystemContext` does.
//!
//! The JSON is embedded straight from `packages/ui/src/lib/theme/themes/`, so
//! the React app and the native client cannot drift apart.

use crate::model::{Theme, Variant};
use std::sync::OnceLock;

macro_rules! presets {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!(
            "../../../../packages/ui/src/lib/theme/themes/", $name, ".json"
        )))),*]
    };
}

/// `(file id, json)` in the order of the app's `themes` list.
const SOURCES: &[(&str, &str)] = presets!(
    "pichamber-light",
    "pichamber-dark",
    "flexoki-light",
    "flexoki-dark",
    "fields-of-the-shire-dark",
    "fields-of-the-shire-light",
    "aura-dark",
    "aura-light",
    "ayu-dark",
    "ayu-light",
    "carbonfox-dark",
    "carbonfox-light",
    "catppuccin-dark",
    "catppuccin-light",
    "dracula-dark",
    "dracula-light",
    "gruvbox-dark",
    "gruvbox-light",
    "jetbrains-dark",
    "jetbrains-light",
    "kanagawa-dark",
    "kanagawa-light",
    "monokai-dark",
    "monokai-light",
    "nightowl-dark",
    "nightowl-light",
    "nord-dark",
    "nord-light",
    "onedarkpro-dark",
    "onedarkpro-light",
    "solarized-dark",
    "solarized-light",
    "tokyonight-dark",
    "tokyonight-light",
    "vesper-dark",
    "vesper-light",
    "mono-plus-dark",
    "mono-plus-light",
    "mono-dark",
    "mono-light",
    "vitesse-dark-dark",
    "vitesse-light-light",
);

pub const DEFAULT_LIGHT_THEME_ID: &str = "pichamber-light";
pub const DEFAULT_DARK_THEME_ID: &str = "pichamber-dark";

/// Every built-in theme, `withPrColors` applied, in the app's order.
///
/// # Panics
/// Only if an embedded preset is invalid, which the crate's tests rule out.
pub fn presets() -> &'static [Theme] {
    static PRESETS: OnceLock<Vec<Theme>> = OnceLock::new();
    PRESETS.get_or_init(|| {
        SOURCES
            .iter()
            .map(|(id, json)| match Theme::from_json(json) {
                Ok(theme) => theme.with_pr_colors(),
                Err(err) => panic!("built-in theme {id} is invalid: {err:#}"),
            })
            .collect()
    })
}

/// `getThemeById`: a built-in theme by id, accepting the old `app-light` /
/// `app-dark` ids.
pub fn preset(id: &str) -> Option<&'static Theme> {
    let id = match id {
        "app-light" => DEFAULT_LIGHT_THEME_ID,
        "app-dark" => DEFAULT_DARK_THEME_ID,
        other => other,
    };
    presets().iter().find(|t| t.metadata.id == id)
}

/// `getDefaultTheme`: the default built-in theme for a variant.
pub fn default_theme(variant: Variant) -> &'static Theme {
    let id = if variant.is_dark() {
        DEFAULT_DARK_THEME_ID
    } else {
        DEFAULT_LIGHT_THEME_ID
    };
    preset(id)
        .filter(|t| t.metadata.variant == variant)
        .or_else(|| presets().iter().find(|t| t.metadata.variant == variant))
        .unwrap_or(&presets()[0])
}

/// The themes a client can pick from: user themes first (so they override a
/// built-in with the same id), then built-ins, de-duplicated by id
/// (`availableThemes` in `ThemeSystemContext.tsx`).
#[derive(Clone, Debug, Default)]
pub struct ThemeRegistry {
    custom: Vec<Theme>,
}

impl ThemeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the user themes, e.g. with the `themes` array of `GET /api/pi/themes`.
    /// Like the app, invalid entries are skipped and their errors returned, and
    /// user themes are used as given (no `withPrColors`).
    pub fn set_custom_json<'a>(
        &mut self,
        documents: impl IntoIterator<Item = &'a str>,
    ) -> Vec<anyhow::Error> {
        let mut errors = Vec::new();
        self.custom.clear();
        for json in documents {
            match Theme::from_json(json) {
                Ok(theme) => self.custom.push(theme),
                Err(err) => errors.push(err),
            }
        }
        errors
    }

    /// Replaces the user themes with already-parsed ones.
    pub fn set_custom(&mut self, themes: Vec<Theme>) {
        self.custom = themes;
    }

    /// All available themes, user themes first, unique by id.
    pub fn available(&self) -> Vec<&Theme> {
        let mut seen = std::collections::HashSet::new();
        self.custom
            .iter()
            .chain(presets())
            .filter(|t| seen.insert(t.metadata.id.as_str()))
            .collect()
    }

    /// A theme by exact id (user themes win).
    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.available().into_iter().find(|t| t.metadata.id == id)
    }

    /// `ensureThemeById`: the theme with `id` if it has `variant`, else the first
    /// available theme of that variant, else the default built-in.
    pub fn ensure(&self, id: &str, variant: Variant) -> &Theme {
        let available = self.available();
        if let Some(theme) = available.iter().find(|t| t.metadata.id == id)
            && theme.metadata.variant == variant
        {
            return theme;
        }
        available
            .into_iter()
            .find(|t| t.metadata.variant == variant)
            .unwrap_or_else(|| default_theme(variant))
    }
}
