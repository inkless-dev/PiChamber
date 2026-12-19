//! `Icon` element: a PiChamber icon tinted with a colour, like `<Icon name=".." />` in React.

use gpui_kit::{
    App, Hsla, InteractiveElement, IntoElement, RenderOnce, SharedString, Styled, Window, px, svg,
};

use crate::assets::icon_path;

#[derive(IntoElement)]
pub struct Icon {
    name: &'static str,
    size: f32,
    color: Option<Hsla>,
    group_hover: Option<(SharedString, Hsla)>,
    rotate_deg: f32,
}

impl Icon {
    /// `name` is an icon name from `packages/ui/src/components/icon/icons.ts`.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            size: 16.0,
            color: None,
            group_hover: None,
            rotate_deg: 0.0,
        }
    }

    /// Square size in logical px (React default is `size-4`, 16 px).
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// Rotate clockwise by `degrees` (`-rotate-90` is `-90.0`).
    pub fn rotate(mut self, degrees: f32) -> Self {
        self.rotate_deg = degrees;
        self
    }

    /// Colour while the ancestor `.group(group)` is hovered. GPUI's `svg` does not inherit the
    /// text colour, so a parent's `hover` cannot recolour the icon by itself.
    pub fn group_hover_color(mut self, group: impl Into<SharedString>, color: Hsla) -> Self {
        self.group_hover = Some((group.into(), color));
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let el = svg()
            .path(icon_path(self.name))
            .size(px(self.size))
            .flex_none();
        let el = if self.rotate_deg == 0.0 {
            el
        } else {
            el.with_transformation(gpui_kit::Transformation::rotate(gpui_kit::radians(
                self.rotate_deg.to_radians(),
            )))
        };
        let el = match self.color {
            Some(c) => el.text_color(c),
            None => el,
        };
        match self.group_hover {
            Some((group, c)) => el.group_hover(group, move |s| s.text_color(c)),
            None => el,
        }
    }
}
