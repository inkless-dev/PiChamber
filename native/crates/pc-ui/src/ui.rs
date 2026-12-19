//! The app-wide UI context: active palette, resolved fonts and spacing scale.

use gpui_kit::{App, FontWeight, Global, Styled, px};
use pc_theme::Theme;

use crate::fonts::Fonts;
use crate::palette::Palette;
use crate::tokens::{Spacing, text, ui_line_height};

pub struct Ui {
    pub palette: Palette,
    pub fonts: Fonts,
    pub spacing: Spacing,
}

impl Global for Ui {}

impl Ui {
    pub fn new(theme: &Theme, fonts: Fonts) -> Self {
        Self {
            palette: Palette::new(theme),
            fonts,
            spacing: Spacing::default(),
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn set_theme(theme: &Theme, cx: &mut App) {
        cx.global_mut::<Self>().palette = Palette::new(theme);
        cx.refresh_windows();
    }
}

/// The `typography-*` classes (plus Tailwind `text-xs` where the React UI uses it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typo {
    /// `typography-ui-label`: 14 / 20.
    UiLabel,
    /// `typography-ui-header`: 15 / 22.
    UiHeader,
    /// `typography-meta`: 13 / 19.
    Meta,
    /// `typography-micro`: 12 / 17.
    Micro,
    /// Tailwind `text-xs`: 12 / 16.
    Xs,
    /// `typography-markdown`: 14, line height set by the markdown styles.
    Markdown,
}

impl Typo {
    pub fn size(self) -> f32 {
        match self {
            Self::UiLabel => text::UI_LABEL,
            Self::UiHeader => text::UI_HEADER,
            Self::Meta => text::META,
            Self::Micro | Self::Xs => text::MICRO,
            Self::Markdown => text::MARKDOWN,
        }
    }

    pub fn line_height(self) -> f32 {
        match self {
            Self::Xs => 16.0,
            Self::Markdown => 20.0,
            other => ui_line_height(other.size()),
        }
    }
}

/// Typography helpers for any styled element.
pub trait TypoExt: Styled + Sized {
    fn typo(self, t: Typo) -> Self {
        self.text_size(px(t.size()))
            .line_height(px(t.line_height()))
    }

    fn medium(self) -> Self {
        self.font_weight(FontWeight::MEDIUM)
    }
}

impl<T: Styled> TypoExt for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_heights_match_chrome() {
        // Values measured in the React UI (native/tools/parity/dump-layout.mjs).
        assert_eq!(Typo::UiLabel.line_height(), 20.0);
        assert_eq!(Typo::Meta.line_height(), 19.0);
        assert_eq!(Typo::Micro.line_height(), 17.0);
        assert_eq!(Typo::Xs.line_height(), 16.0);
    }
}
