//! PiChamber design system on GPUI: size tokens, fonts, motion, icons.
//!
//! Every value mirrors `packages/ui/src/styles/*.css` and the React components, so native
//! screens match the web UI. Colours come from `pc-theme`.

pub mod assets;
pub mod button;
mod file_icon_tables;
pub mod file_icons;
pub mod fonts;
#[rustfmt::skip]
mod icons_gen;
pub mod hover_fade;
pub mod icon;
pub mod middle_truncate;
pub mod motion;
pub mod palette;
pub mod popover;
pub mod progress_ring;
pub mod project_icon;
pub mod rich_text;
pub mod scrollbar;
pub mod selection;
pub mod smooth_scroll;
pub mod text_button;
pub mod tokens;
pub mod tooltip;
pub mod typeahead;
pub mod ui;
pub mod working_mark;

pub use assets::Assets;
pub use button::{IconButton, Tone};
pub use file_icons::{file_type_icon_id, file_type_icon_ids, file_type_icon_svg};
pub use icon::Icon;
pub use palette::Palette;
pub use project_icon::{IconImage, IconTone, ProjectIcon, classify_icon_tone};
pub use rich_text::{Ink, RichRun, RichText};
pub use text_button::{Button, Size as ButtonSize, Variant as ButtonVariant};
pub use tooltip::{Placement, Side, Tip, TipBuilder, TipContent};
pub use ui::{Typo, TypoExt, Ui};
pub use working_mark::WorkingMark;
