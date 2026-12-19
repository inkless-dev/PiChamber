//! PiChamber theme JSON loader and token derivation: a faithful port of the
//! React app's `cssGenerator.ts`, `inkStates.ts` and `contrast.ts`, so the native
//! client draws every theme with the exact colours the web UI does.
//!
//! ```
//! let theme = pc_theme::preset("pichamber-dark").unwrap();
//! let tokens = pc_theme::derive_tokens(theme);
//! assert_eq!(tokens.get("background"), Some("#0f0f12"));
//! let border = tokens.color("--border").unwrap();
//! assert!(border.a < 1.0);
//! ```
//!
//! See the crate README for the mirrored TypeScript files and the golden test.

mod color;
pub mod contrast;
mod css_fns;
mod generator;
mod ink;
mod js;
mod model;
mod presets;
mod tokens;
mod typography;

pub use color::Rgba;
pub use contrast::{
    MIN_TEXT_CONTRAST, contrast_ratio, derive_subtle, ensure_contrast, relative_luminance,
};
pub use generator::derive_tokens;
pub use ink::with_ink_states;
pub use model::{
    Colors, InteractiveColors, Metadata, OrderedMap, PrimaryColors, StatusColors, SurfaceColors,
    SyntaxBase, SyntaxColors, Theme, Variant,
};
pub use presets::{
    DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, ThemeRegistry, default_theme, preset, presets,
};
pub use tokens::Tokens;

/// Parses and validates a user theme JSON document (e.g. one served from
/// `~/.config/pichamber/themes/*.json` by `GET /api/pi/themes`).
pub fn load_theme_json(json: &str) -> anyhow::Result<Theme> {
    Theme::from_json(json)
}
