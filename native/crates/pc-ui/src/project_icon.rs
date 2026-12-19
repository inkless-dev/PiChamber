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

#[derive(IntoElement)]
pub struct ProjectIcon {
    label: String,
    image: Option<Arc<Image>>,
    size: f32,
}

impl ProjectIcon {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            image: None,
            size: 16.0,
        }
    }

    pub fn image(mut self, image: Option<Arc<Image>>) -> Self {
        self.image = image;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for ProjectIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let s = self.size;
        let radius = px(s * 0.25);
        if let Some(image) = self.image {
            return img(image)
                .size(px(s))
                .flex_none()
                .rounded(radius)
                .object_fit(ObjectFit::Contain)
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
            .text_color(color)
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
