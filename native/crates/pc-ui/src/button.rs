//! Quiet icon-only buttons as the React chrome uses them: a square or round hit area with a
//! muted icon that turns `foreground` on hover over an `interactive-hover` fill.

use gpui_kit::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    px,
};

use crate::icon::Icon;
use crate::ui::Ui;

/// Nearest-ancestor group name, so nested buttons each light their own icon.
const GROUP: &str = "pc-icon-button";

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    /// `text-muted-foreground hover:text-foreground hover:bg-interactive-hover`.
    Muted,
    /// Window close: `hover:bg-status-error hover:text-status-error-foreground`.
    Danger,
    /// `text-foreground` with no hover fill (composer attach/send).
    Foreground,
    /// `text-muted-foreground hover:text-foreground hover:bg-transparent` (sidebar header
    /// actions on desktop).
    Quiet,
}

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: &'static str,
    width: f32,
    height: f32,
    icon_size: f32,
    radius: f32,
    tone: Tone,
    active: bool,
    window_area: Option<WindowControlArea>,
    on_click: Option<ClickHandler>,
    tooltip: Option<Tooltip>,
    /// Drawn instead of the icon (the Context rail item's usage ring).
    content: Option<gpui_kit::AnyElement>,
}

enum Tooltip {
    Lines(crate::tooltip::TipContent, crate::tooltip::Placement),
    Custom(crate::tooltip::TipBuilder, crate::tooltip::Placement),
}

impl IconButton {
    /// `inline-flex h-8 w-8 rounded-md` with a 16 px icon.
    pub fn new(id: impl Into<ElementId>, icon: &'static str) -> Self {
        Self {
            id: id.into(),
            icon,
            width: 32.0,
            height: 32.0,
            icon_size: 16.0,
            radius: crate::tokens::radius::MD,
            tone: Tone::Muted,
            active: false,
            window_area: None,
            on_click: None,
            tooltip: None,
            content: None,
        }
    }

    pub fn size(mut self, side: f32) -> Self {
        self.width = side;
        self.height = side;
        self
    }

    pub fn dims(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = size;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Pressed/selected look (`text-foreground` with the selection fill).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Native window-control hit-testing (Windows: snap layouts on maximize).
    pub fn window_area(mut self, area: WindowControlArea) -> Self {
        self.window_area = Some(area);
        self
    }

    /// A tooltip on hover (`<Tooltip>` around the button).
    pub fn tooltip(
        mut self,
        text: impl Into<SharedString>,
        placement: crate::tooltip::Placement,
    ) -> Self {
        self.tooltip = Some(Tooltip::Lines(
            crate::tooltip::TipContent::text(text),
            placement,
        ));
        self
    }

    /// A tooltip that draws its own card.
    pub fn tooltip_custom(
        mut self,
        build: crate::tooltip::TipBuilder,
        placement: crate::tooltip::Placement,
    ) -> Self {
        self.tooltip = Some(Tooltip::Custom(build, placement));
        self
    }

    /// Draw `content` in place of the icon.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// A tooltip with several lines.
    pub fn tooltip_content(
        mut self,
        content: crate::tooltip::TipContent,
        placement: crate::tooltip::Placement,
    ) -> Self {
        self.tooltip = Some(Tooltip::Lines(content, placement));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fade = crate::hover_fade::track(self.id.clone(), window, cx);
        let p = &Ui::get(cx).palette;
        let (hover_bg, hover_fg): (Hsla, Hsla) = match self.tone {
            Tone::Muted => (p.c("interactive-hover"), p.c("foreground")),
            Tone::Danger => (p.c("status-error"), p.c("status-error-foreground")),
            Tone::Foreground | Tone::Quiet => (gpui_kit::transparent_black(), p.c("foreground")),
        };
        let fg = if self.active || self.tone == Tone::Foreground {
            p.c("foreground")
        } else {
            p.c("muted-foreground")
        };
        let rest_bg = if self.active {
            p.c("interactive-selection")
        } else {
            gpui_kit::transparent_black()
        };
        let color = fade.mix(fg, hover_fg);
        let mut el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(self.width))
            .h(px(self.height))
            .rounded(px(self.radius))
            .text_color(color)
            .bg(fade.mix(rest_bg, hover_bg))
            .cursor_pointer()
            // Keep window drags from starting under a button.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .group(GROUP)
            .child(match self.content {
                Some(content) => content,
                None => Icon::new(self.icon)
                    .size(self.icon_size)
                    .color(color)
                    .into_any_element(),
            });
        el = fade.listen(el);
        if let Some(area) = self.window_area {
            el = el.window_control_area(area);
        }
        match self.tooltip {
            Some(Tooltip::Lines(content, placement)) => {
                el = crate::tooltip::Tip::tip_content(el, content, placement);
            }
            Some(Tooltip::Custom(build, placement)) => {
                el = crate::tooltip::Tip::tip_custom(el, build, placement);
            }
            None => {}
        }
        if let Some(f) = self.on_click {
            el = el.on_click(f);
        }
        el
    }
}
