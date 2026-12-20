//! Tooltips: `components/ui/tooltip.tsx` (base-ui) as PiChamber uses it.
//!
//! The app's `TooltipProvider` opens tooltips with no delay. Placement is base-ui's: a side
//! (top by default) with an offset, centred on the trigger, flipped to the other side when it
//! does not fit, and kept 5 px inside the window (`collisionPadding`). The surface is
//! `oc-glass-tooltip`, drawn opaque like the popovers (no backdrop blur), with a `border/60`
//! border, `rounded-xl px-3 py-1.5 typography-meta`. Its arrow is an empty element in React, so
//! nothing is drawn for it. It fades in over 150 ms (React also scales from 95%, which GPUI
//! cannot do to a div) and closes at once.
//!
//! GPUI's own tooltip machinery does the hover tracking, dismissal on click and scroll, and the
//! layering; [`Tip::tip`] only measures the trigger and draws the tooltip against it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Bounds, Context, IntoElement, ParentElement, Pixels,
    Render, SharedString, Size, StatefulInteractiveElement, Styled, Window, anchored, canvas, div,
    point, px, size,
};

use crate::popover::{RADIUS, mix};
use crate::{Typo, TypoExt, Ui};

/// `duration-150`.
const FADE: Duration = Duration::from_millis(150);
/// base-ui's default `collisionPadding`.
const PADDING: f32 = 5.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    fn flipped(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// `TooltipContent`'s `side` and `sideOffset`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Placement {
    pub side: Side,
    pub offset: f32,
    /// `delayDuration` on the `Tooltip` (the provider's is 0).
    pub delay_ms: u64,
}

impl Placement {
    pub const fn new(side: Side, offset: f32) -> Self {
        Self {
            side,
            offset,
            delay_ms: 0,
        }
    }

    pub const fn delayed(mut self, ms: u64) -> Self {
        self.delay_ms = ms;
        self
    }
}

/// One line of tooltip text.
#[derive(Clone, Debug, PartialEq)]
pub struct TipLine {
    pub text: SharedString,
    pub typo: Typo,
    pub muted: bool,
}

/// A tooltip's lines, stacked `gap` apart.
#[derive(Clone, Debug, PartialEq)]
pub struct TipContent {
    pub lines: Vec<TipLine>,
    pub gap: f32,
    /// A `max-w-*` on the content: the text wraps at this width instead of staying on one line.
    pub max_width: Option<f32>,
}

impl TipContent {
    /// `<p>{text}</p>`: one `typography-meta` line.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self {
            lines: vec![TipLine {
                text: text.into(),
                typo: Typo::Meta,
                muted: false,
            }],
            gap: 0.,
            max_width: None,
        }
    }

    /// `max-w-*`: wrap at `width`.
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Adds a muted line in `typo`.
    pub fn muted_line(mut self, text: impl Into<SharedString>, typo: Typo) -> Self {
        self.lines.push(TipLine {
            text: text.into(),
            typo,
            muted: true,
        });
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }
}

/// A tooltip body that draws its own surface (React's `className="p-0 border-0 bg-transparent
/// shadow-none"` around a custom card).
pub type TipBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
enum Body {
    Lines(TipContent),
    Custom(TipBuilder),
}

/// Adds a tooltip to a stateful element.
pub trait Tip: StatefulInteractiveElement + ParentElement + Sized {
    fn tip(self, text: impl Into<SharedString>, placement: Placement) -> Self {
        self.tip_content(TipContent::text(text), placement)
    }

    /// A tooltip anchored to the element, shown at once.
    fn tip_content(self, content: TipContent, placement: Placement) -> Self {
        attach(self, Body::Lines(content), placement)
    }

    /// A tooltip whose body draws its own surface.
    fn tip_custom(self, build: TipBuilder, placement: Placement) -> Self {
        attach(self, Body::Custom(build), placement)
    }

    /// An HTML `title`: the browser's tooltip, shown by the pointer after GPUI's usual delay.
    fn title(self, text: impl Into<SharedString>) -> Self {
        let body = Body::Lines(TipContent::text(text));
        self.tooltip(move |_, cx| {
            let view = TooltipView {
                body: body.clone(),
                placement: None,
                trigger: Bounds::default(),
                size: Rc::new(Cell::new(None)),
                shown: Instant::now(),
            };
            AnyView::from(cx.new(|_| view))
        })
    }
}

fn attach<T: StatefulInteractiveElement + ParentElement>(
    el: T,
    body: Body,
    placement: Placement,
) -> T {
    let trigger = Rc::new(Cell::new(Bounds::default()));
    let measure = trigger.clone();
    el.child(
        canvas(move |b, _, _| measure.set(b), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
    )
    .tooltip(move |_, cx| {
        let view = TooltipView {
            body: body.clone(),
            placement: Some(placement),
            trigger: trigger.get(),
            size: Rc::new(Cell::new(None)),
            shown: Instant::now(),
        };
        AnyView::from(cx.new(|_| view))
    })
    .tooltip_show_delay(Duration::from_millis(placement.delay_ms))
}

impl<T: StatefulInteractiveElement + ParentElement> Tip for T {}

struct TooltipView {
    body: Body,
    /// `None` for a `title`: GPUI places it by the pointer.
    placement: Option<Placement>,
    trigger: Bounds<Pixels>,
    /// Measured on the first frame, which draws nothing visible, and again on each frame
    /// after.
    size: Rc<Cell<Option<Size<Pixels>>>>,
    shown: Instant,
}

impl Render for TooltipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let p = &ui.palette;
        let sans = ui.fonts.sans.clone();
        let fill = mix(
            p.c("surface-elevated"),
            p.c("background"),
            if p.dark { 0.64 } else { 0.62 },
        );
        let border = p.c("border").opacity(0.6);
        let foreground = p.c("surface-elevated-foreground");
        let muted = p.c("muted-foreground");
        let measured = self.size.get();
        let viewport = window.viewport_size();
        let (origin, fade) = match measured {
            Some(s) => {
                let elapsed = self.shown.elapsed();
                if elapsed < FADE {
                    window.request_animation_frame();
                }
                let t = (elapsed.as_secs_f32() / FADE.as_secs_f32()).min(1.);
                (
                    self.placement
                        .map(|pl| place(self.trigger, s, pl, viewport)),
                    // `ease-out`.
                    crate::motion::CubicBezier::new(0., 0., 0.2, 1.).ease(t),
                )
            }
            None => {
                // Measure first: the next frame places it. (A plain notify here can be lost:
                // GPUI draws tooltip views during prepaint.)
                window.request_animation_frame();
                (Some(point(px(0.), px(0.))), 0.)
            }
        };
        let measure = self.size.clone();
        let content = match &self.body {
            Body::Lines(content) => content.clone(),
            Body::Custom(build) => {
                let card = build(window, cx);
                return place_surface(
                    origin,
                    div()
                        .relative()
                        .opacity(fade)
                        .font_family(sans)
                        .child(card)
                        .child(measure_canvas(measure, 0.)),
                );
            }
        };
        let surface = div()
            .relative()
            .opacity(fade)
            .font_family(sans)
            .rounded(px(RADIUS))
            .border_1()
            .border_color(border)
            .bg(fill)
            .px_3()
            .py(px(6.))
            .typo(Typo::Meta)
            .text_color(foreground)
            .map(|d| match content.max_width {
                Some(w) => d.max_w(px(w)),
                None => d.whitespace_nowrap(),
            })
            .flex()
            .flex_col()
            .gap(px(content.gap))
            .children(content.lines.iter().map(|line| {
                div()
                    .typo(line.typo)
                    .when(line.muted, |d| d.text_color(muted))
                    .child(line.text.clone())
            }))
            // The 1 px border is outside the measuring canvas.
            .child(measure_canvas(measure, 2.));
        place_surface(origin, surface)
    }
}

/// Records the surface's size on its first paint. An absolute child fills the padding box, so
/// `border` (both sides together) is added back.
fn measure_canvas(measure: Rc<Cell<Option<Size<Pixels>>>>, border: f32) -> impl IntoElement {
    canvas(
        move |b, window, _| {
            // Re-measured every frame: a custom body can grow after it first shows (an image
            // decodes), and the next frame places it again.
            let next = Some(size(b.size.width + px(border), b.size.height + px(border)));
            let previous = measure.replace(next);
            if previous.is_some() && previous != next {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Anchors the surface at `origin`; a `title` (`None`) stays where GPUI puts it.
fn place_surface(origin: Option<gpui_kit::Point<Pixels>>, surface: gpui_kit::Div) -> AnyElement {
    match origin {
        Some(origin) => anchored()
            .position(origin)
            .child(surface)
            .into_any_element(),
        None => surface.into_any_element(),
    }
}

/// base-ui's placement: the side if it fits, else the opposite side; centred on the trigger
/// and shifted to stay [`PADDING`] inside the viewport.
fn place(
    trigger: Bounds<Pixels>,
    tip: Size<Pixels>,
    placement: Placement,
    viewport: Size<Pixels>,
) -> gpui_kit::Point<Pixels> {
    let (tx, ty) = (f32::from(trigger.origin.x), f32::from(trigger.origin.y));
    let (tw, th) = (
        f32::from(trigger.size.width),
        f32::from(trigger.size.height),
    );
    let (w, h) = (f32::from(tip.width), f32::from(tip.height));
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let off = placement.offset;
    let at = |side: Side| match side {
        Side::Top => (tx + (tw - w) / 2., ty - off - h),
        Side::Bottom => (tx + (tw - w) / 2., ty + th + off),
        Side::Left => (tx - off - w, ty + (th - h) / 2.),
        Side::Right => (tx + tw + off, ty + (th - h) / 2.),
    };
    let fits = |side: Side| {
        let (x, y) = at(side);
        match side {
            Side::Top => y >= PADDING,
            Side::Bottom => y + h <= vh - PADDING,
            Side::Left => x >= PADDING,
            Side::Right => x + w <= vw - PADDING,
        }
    };
    let side = if !fits(placement.side) && fits(placement.side.flipped()) {
        placement.side.flipped()
    } else {
        placement.side
    };
    let (x, y) = at(side);
    // Whole pixels, as Chromium snaps the positioned popup.
    let clamp = |v: f32, len: f32, max: f32| v.min(max - PADDING - len).max(PADDING).round();
    point(px(clamp(x, w, vw)), px(clamp(y, h, vh)))
}

/// For tests and callers that need the placement without a window.
pub fn placement_origin(
    trigger: Bounds<Pixels>,
    tip: Size<Pixels>,
    placement: Placement,
    viewport: Size<Pixels>,
) -> (f32, f32) {
    let p = place(trigger, tip, placement, viewport);
    (f32::from(p.x), f32::from(p.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    const VIEW: (f32, f32) = (1440., 900.);

    fn at(trigger: Bounds<Pixels>, w: f32, h: f32, side: Side, off: f32) -> (f32, f32) {
        placement_origin(
            trigger,
            size(px(w), px(h)),
            Placement::new(side, off),
            size(px(VIEW.0), px(VIEW.1)),
        )
    }

    #[test]
    fn matches_reacts_sidebar_header_tooltips() {
        // "Hide sessions (Ctrl + Alt + L)": bottom, offset 0, trigger 236,8 32x32.
        let (x, y) = at(b(236., 8., 32., 32.), 215.2, 33., Side::Bottom, 0.);
        assert_eq!((x, y), (144., 40.));
        // "Search sessions": bottom, offset 4, trigger 210,56 24x24.
        let (x, y) = at(b(210., 56., 24., 24.), 129.7, 33., Side::Bottom, 4.);
        assert_eq!((x, y), (157., 84.));
    }

    #[test]
    fn flips_when_the_side_does_not_fit_and_stays_inside() {
        let (_, y) = at(b(100., 10., 20., 20.), 80., 33., Side::Top, 4.);
        assert_eq!(y, 34.);
        let (x, _) = at(b(1430., 400., 10., 20.), 120., 33., Side::Top, 4.);
        assert_eq!(x, (VIEW.0 - PADDING - 120.).round());
    }
}
