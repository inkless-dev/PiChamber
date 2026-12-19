//! `Icon` element: a PiChamber icon tinted with a colour, like `<Icon name=".." />` in React.

use gpui_kit::{App, Hsla, IntoElement, RenderOnce, Styled, Window, px, svg};

use crate::assets::icon_path;

#[derive(IntoElement)]
pub struct Icon {
    name: &'static str,
    size: f32,
    color: Option<Hsla>,
}

impl Icon {
    /// `name` is an icon name from `packages/ui/src/components/icon/icons.ts`.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            size: 16.0,
            color: None,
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
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let el = svg()
            .path(icon_path(self.name))
            .size(px(self.size))
            .flex_none();
        match self.color {
            Some(c) => el.text_color(c),
            None => el,
        }
    }
}
