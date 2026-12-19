//! PiChamber design system on GPUI: size tokens, fonts, motion, icons.
//!
//! Every value mirrors `packages/ui/src/styles/*.css` and the React components, so native
//! screens match the web UI. Colours come from `pc-theme`.

pub mod assets;
pub mod fonts;
#[rustfmt::skip]
mod icons_gen;
pub mod icon;
pub mod motion;
pub mod tokens;

pub use assets::Assets;
pub use icon::Icon;
