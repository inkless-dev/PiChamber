//! Project icon: the project's own image when it has one, otherwise its first letter on a tint
//! derived from its name (`components/ui/ProjectIcon.tsx`, `lib/projectIdentity.ts`).

use std::sync::Arc;

use gpui_kit::{
    App, FontWeight, Image, IntoElement, ObjectFit, ParentElement, RenderOnce, Styled, StyledImage,
    Window, div, img, px,
};

use crate::ui::Ui;

/// Theme colours with distinct hues in every built-in theme (`PROJECT_MARK_COLORS`).
pub const MARK_COLORS: [&str; 7] = [
    "syntax-keyword",
    "syntax-string",
    "syntax-number",
    "syntax-function",
    "syntax-type",
    "syntax-variable",
    "primary",
];

/// `markText`: the first letter or digit, upper-cased; `?` when there is none.
/// (The TS normalizes to NFKC first; that only changes compatibility characters.)
pub fn mark_text(label: &str) -> String {
    label
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

/// `markColor`: a 31-multiplier hash over the trimmed, lower-cased code points.
pub fn mark_color(label: &str) -> &'static str {
    let mut hash: u32 = 0;
    for c in label.trim().to_lowercase().chars() {
        hash = hash.wrapping_mul(31).wrapping_add(c as u32);
    }
    MARK_COLORS[hash as usize % MARK_COLORS.len()]
}

/// Whether an icon is almost entirely dark, almost entirely light, or mixed
/// (`lib/projectIconTone.ts`). A one-tone icon that matches the theme would vanish, so it sits on
/// a plate in the theme's text colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IconTone {
    Dark,
    Light,
    #[default]
    Mixed,
}

/// Pixels at least this opaque count toward the tone.
const MIN_ALPHA: u8 = 96;
const DARK_LUMINANCE: f64 = 0.12;
const LIGHT_LUMINANCE: f64 = 0.6;
/// Share of opaque pixels that may be of the other kind before an icon is mixed.
const TOLERANCE: f64 = 0.1;

/// `classifyIconTone` over RGBA pixels (React samples a 16×16 canvas).
pub fn classify_icon_tone(rgba: &[u8]) -> IconTone {
    let (mut opaque, mut not_dark, mut not_light) = (0u32, 0u32, 0u32);
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < MIN_ALPHA {
            continue;
        }
        opaque += 1;
        let l = pc_theme::contrast::relative_luminance(
            f64::from(px[0]),
            f64::from(px[1]),
            f64::from(px[2]),
        );
        if l > DARK_LUMINANCE {
            not_dark += 1;
        }
        if l < LIGHT_LUMINANCE {
            not_light += 1;
        }
    }
    if opaque == 0 {
        return IconTone::Mixed;
    }
    let share = |n: u32| f64::from(n) / f64::from(opaque);
    if share(not_dark) <= TOLERANCE {
        IconTone::Dark
    } else if share(not_light) <= TOLERANCE {
        IconTone::Light
    } else {
        IconTone::Mixed
    }
}

/// A decoded icon and its tone.
#[derive(Clone, Debug, PartialEq)]
pub struct IconImage {
    pub image: Arc<Image>,
    pub tone: IconTone,
}

#[derive(IntoElement)]
pub struct ProjectIcon {
    label: String,
    image: Option<IconImage>,
    size: f32,
    /// The letter's colour when the context forces one (a select item's
    /// `[&_svg:not([class*='text-'])]:text-muted-foreground`); the tint stays.
    letter: Option<gpui_kit::Hsla>,
}

impl ProjectIcon {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            image: None,
            size: 16.0,
            letter: None,
        }
    }

    pub fn image(mut self, image: Option<IconImage>) -> Self {
        self.image = image;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn letter_color(mut self, color: gpui_kit::Hsla) -> Self {
        self.letter = Some(color);
        self
    }
}

impl RenderOnce for ProjectIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = self.size;
        let radius = px(s * 0.25);
        if let Some(icon) = self.image {
            let p = &Ui::get(cx).palette;
            let bg = p.c("background");
            let dark_theme = p.dark;
            let plate = matches!(
                (icon.tone, dark_theme),
                (IconTone::Dark, true) | (IconTone::Light, false)
            );
            if !plate {
                return img(icon.image)
                    .size(px(s))
                    .flex_none()
                    .rounded(radius)
                    .object_fit(ObjectFit::Contain)
                    .into_any_element();
            }
            // `.dark img[data-icon-tone="dark"]`: `color-mix(foreground 92%, background)`, 1 px
            // padding inside the same 25% radius.
            let fg = p.c("foreground").to_rgb();
            let b = bg.to_rgb();
            let mix = |f: f32, g: f32| f * 0.92 + g * 0.08;
            let plate_color = gpui_kit::Rgba {
                r: mix(fg.r, b.r),
                g: mix(fg.g, b.g),
                b: mix(fg.b, b.b),
                a: 1.0,
            };
            return div()
                .size(px(s))
                .flex_none()
                .p(px(1.))
                .rounded(radius)
                .bg(plate_color)
                .child(
                    img(icon.image)
                        .size(px(s - 2.))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element();
        }
        let color = Ui::get(cx).palette.c(mark_color(&self.label));
        // The SVG letter: font-size 10.5 in a 16-unit box, baseline at 11.7.
        let font = s * 10.5 / 16.0;
        div()
            .size(px(s))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(radius)
            .bg(color.opacity(0.2))
            .text_color(self.letter.unwrap_or(color))
            .text_size(px(font))
            .line_height(px(s))
            .font_weight(FontWeight::BOLD)
            .child(mark_text(&self.label))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_match_the_web_ui() {
        assert_eq!(mark_text("Dotfiles"), "D");
        assert_eq!(mark_text("  42-things"), "4");
        assert_eq!(mark_text("--"), "?");
        // The dark reference capture draws "Dotfiles" in #a5b4fc, pichamber-dark's syntax-keyword.
        assert_eq!(mark_color("Dotfiles"), "syntax-keyword");
        assert_eq!(mark_color(" DOTFILES "), "syntax-keyword");
    }
}
