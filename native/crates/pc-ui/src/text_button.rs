//! The shared React `Button` (`components/ui/button.tsx`) for the variants and sizes the
//! native views use: `default` (primary tint), `outline`, `secondary`, `ghost`; `xs`, `sm`.
//! Disabled draws at 50% and takes no clicks (`disabled:pointer-events-none opacity-50`).
//!
//! Radii: React rounds with `[corner-shape:squircle]` at `rounded-[50px]` where supported;
//! Chrome draws that close to the plain fallback radius (`xs` 7 px, `sm` 9 px), used here.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::icon::Icon;
use crate::ui::{Typo, TypoExt, Ui};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// `TINT_PRIMARY`: pale primary fill, primary text, soft primary border.
    Default,
    /// `bg-surface-elevated text-foreground border-border/60 hover:bg-interactive-hover`.
    Outline,
    /// `bg-interactive-hover text-foreground hover:bg-interactive-active`.
    Secondary,
    /// `text-foreground hover:bg-interactive-hover`.
    Ghost,
    /// `border-border/60 bg-transparent text-foreground hover:bg-interactive-hover`.
    Chip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// `h-6 gap-1 px-2 typography-meta`, `px-1.5` with an icon.
    Xs,
    /// `h-8 gap-1.5 px-2.5`, `px-2` with an icon; `typography-ui-label`.
    Sm,
    /// `h-9 px-3.5`, `px-3` with an icon; the base `gap-2 rounded-[10px]`.
    Default,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<&'static str>,
    variant: Variant,
    size: Size,
    disabled: bool,
    muted: bool,
    pad_x: Option<f32>,
    icon_size: Option<f32>,
    height: Option<f32>,
    typo: Option<Typo>,
    pressed: bool,
    trailing_icon: Option<&'static str>,
    tip: Option<(crate::tooltip::TipContent, crate::tooltip::Placement)>,
    on_click: Option<ClickHandler>,
    weight: FontWeight,
    full_width: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            variant: Variant::Default,
            size: Size::Sm,
            disabled: false,
            muted: false,
            pad_x: None,
            icon_size: None,
            height: None,
            typo: None,
            pressed: false,
            trailing_icon: None,
            tip: None,
            on_click: None,
            weight: FontWeight::MEDIUM,
            full_width: false,
        }
    }

    /// `!font-normal`: the label at normal weight.
    pub fn normal_weight(mut self) -> Self {
        self.weight = FontWeight::NORMAL;
        self
    }

    /// `w-full`.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `text-muted-foreground hover:text-foreground` (the dialog's Esc).
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Override the horizontal padding (a call site's `px-*`).
    pub fn pad_x(mut self, pad: f32) -> Self {
        self.pad_x = Some(pad);
        self
    }

    /// Override the icon's size (a call site's `size-3.5`).
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// Override the height (a call site's `h-*`).
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// Override the text style (a call site's `typography-*`).
    pub fn typo(mut self, typo: Typo) -> Self {
        self.typo = Some(typo);
        self
    }

    /// `aria-pressed`: the chip variant's pressed tint.
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    /// An icon after the label.
    pub fn trailing_icon(mut self, icon: Option<&'static str>) -> Self {
        self.trailing_icon = icon;
        self
    }

    /// A tooltip on the button.
    pub fn tip(
        mut self,
        content: crate::tooltip::TipContent,
        placement: crate::tooltip::Placement,
    ) -> Self {
        self.tip = Some((content, placement));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fade = crate::hover_fade::track(self.id.clone(), window, cx);
        let p = &Ui::get(cx).palette;
        let dark = p.dark;
        let (bg, hover_bg, fg, border) = match self.variant {
            Variant::Default => {
                let (bg, hover, border) = if dark {
                    (
                        p.mix("primary-base", 16.0, None),
                        p.mix("primary-base", 22.0, None),
                        p.mix("primary-base", 20.0, None),
                    )
                } else {
                    (
                        p.mix("primary-base", 10.0, Some("background")),
                        p.mix("primary-base", 16.0, Some("background")),
                        p.mix("primary-base", 12.0, None),
                    )
                };
                (Some(bg), Some(hover), p.c("primary-base"), Some(border))
            }
            Variant::Outline => (
                Some(p.c("surface-elevated")),
                Some(p.c("interactive-hover")),
                p.c("foreground"),
                Some(p.c("border/60")),
            ),
            Variant::Secondary => (
                Some(p.c("interactive-hover")),
                Some(p.c("interactive-active")),
                p.c("foreground"),
                None,
            ),
            // `aria-pressed:`: the primary tint, as `TINT_PRIMARY`.
            Variant::Chip if self.pressed => {
                if dark {
                    (
                        Some(p.mix("primary-base", 16.0, None)),
                        Some(p.mix("primary-base", 16.0, Some("background"))),
                        p.c("primary-base"),
                        Some(p.mix("primary-base", 20.0, None)),
                    )
                } else {
                    (
                        Some(p.mix("primary-base", 10.0, Some("background"))),
                        Some(p.mix("primary-base", 16.0, Some("background"))),
                        p.c("primary-base"),
                        Some(p.mix("primary-base", 12.0, None)),
                    )
                }
            }
            Variant::Chip => (
                None,
                Some(p.c("interactive-hover")),
                p.c("foreground"),
                Some(p.c("border/60")),
            ),
            Variant::Ghost => (
                None,
                Some(p.c("interactive-hover")),
                p.c("foreground"),
                None,
            ),
        };
        let (fg, hover_fg) = if self.muted {
            (p.c("muted-foreground"), p.c("foreground"))
        } else {
            (fg, fg)
        };
        let (height, gap, pad, radius, typo, icon_size) = match self.size {
            Size::Xs => (
                24.,
                4.,
                if self.icon.is_some() { 6. } else { 8. },
                7.,
                Typo::Meta,
                16.,
            ),
            Size::Sm => (
                32.,
                6.,
                if self.icon.is_some() { 8. } else { 10. },
                9.,
                Typo::UiLabel,
                16.,
            ),
            Size::Default => (
                36.,
                8.,
                if self.icon.is_some() { 12. } else { 14. },
                10.,
                Typo::UiLabel,
                16.,
            ),
        };
        let pad = self.pad_x.unwrap_or(pad);
        let height = self.height.unwrap_or(height);
        let typo = self.typo.unwrap_or(typo);
        let disabled = self.disabled;
        // `transition-[background-color,color] duration-150`: hover fades both ways.
        let t = if disabled { 0. } else { fade.t };
        let lerp = crate::hover_fade::lerp;
        let fg = lerp(fg, hover_fg, t);
        let bg = match (bg, hover_bg) {
            (rest, Some(hover)) => Some(lerp(
                rest.unwrap_or(gpui_kit::transparent_black()),
                hover,
                t,
            )),
            (rest, None) => rest,
        };
        let el = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(height))
            .px(px(pad))
            .gap(px(gap))
            .rounded(px(radius))
            .typo(typo)
            .font_weight(self.weight)
            .when(self.full_width, |d| d.w_full())
            .whitespace_nowrap()
            .text_color(fg)
            .when_some(bg, |d, bg| d.bg(bg))
            .when_some(border, |d, c| d.border_1().border_color(c))
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer())
            .when_some(self.icon, |d, icon| {
                d.child(
                    Icon::new(icon)
                        .size(self.icon_size.unwrap_or(icon_size))
                        .color(fg),
                )
            })
            .child(self.label)
            .when_some(self.trailing_icon, |d, icon| {
                d.child(
                    Icon::new(icon)
                        .size(self.icon_size.unwrap_or(icon_size))
                        .color(fg),
                )
            })
            .when_some(self.tip, |d, (content, placement)| {
                use crate::tooltip::Tip as _;
                d.tip_content(content, placement)
            })
            .when_some(self.on_click.filter(|_| !disabled), |d, f| {
                d.on_click(move |e, w, cx| f(e, w, cx))
            });
        fade.listen(el)
    }
}
