//! The left sidebar's frame (`layout/Sidebar.tsx`, `usePanelSlide.ts`): its width (280–500 px,
//! dragged on a 3 px handle at its right edge and kept across restarts) and the open/close
//! slide. Opening takes the full width at once and slides the content in from the left over
//! 200 ms; closing slides it out, then gives the width back.

use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Styled, Window, div, px,
};
use pc_ui::Ui;
use pc_ui::motion::CubicBezier;

use crate::shell::Shell;

pub const MIN_WIDTH: f32 = 280.;
pub const MAX_WIDTH: f32 = 500.;
/// `PANEL_SLIDE_MS`.
const SLIDE: Duration = Duration::from_millis(200);

/// `PANEL_SLIDE_EASING`.
fn ease(t: f32) -> f32 {
    CubicBezier::new(0.22, 1., 0.36, 1.).ease(t)
}

pub fn clamp_width(width: f32) -> f32 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

/// A drag of the handle: where it started, and the width now.
#[derive(Debug, Clone, Copy)]
struct Resize {
    start_x: f32,
    start_width: f32,
    width: f32,
}

#[derive(Debug)]
pub struct SidebarFrame {
    /// The open width (`sidebarWidth`).
    pub width: f32,
    pub open: bool,
    /// When the last open or close began.
    slide_from: Option<Instant>,
    resize: Option<Resize>,
}

/// How to lay the sidebar out this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The width it takes in the row.
    pub width: f32,
    /// The content's x offset (negative while sliding).
    pub offset: f32,
    pub animating: bool,
}

impl SidebarFrame {
    pub fn new(width: Option<f32>) -> Self {
        Self {
            width: clamp_width(width.unwrap_or(MIN_WIDTH)),
            open: true,
            slide_from: None,
            resize: None,
        }
    }

    pub fn toggle(&mut self, now: Instant) {
        self.open = !self.open;
        self.resize = None;
        self.slide_from = Some(now);
    }

    pub fn resizing(&self) -> bool {
        self.resize.is_some()
    }

    /// The frame at `now`; `None` once closed and slid out.
    pub fn layout(&self, now: Instant) -> Option<Layout> {
        let width = self.resize.map_or(self.width, |r| r.width);
        let t = self.slide_from.map_or(1., |from| {
            (now.saturating_duration_since(from).as_secs_f32() / SLIDE.as_secs_f32()).min(1.)
        });
        let animating = t < 1.;
        if self.open {
            Some(Layout {
                width,
                offset: -width * (1. - ease(t)),
                animating,
            })
        } else if animating {
            Some(Layout {
                width,
                offset: -width * ease(t),
                animating,
            })
        } else {
            None
        }
    }

    pub fn start_resize(&mut self, x: f32) {
        if self.open {
            self.resize = Some(Resize {
                start_x: x,
                start_width: self.width,
                width: self.width,
            });
        }
    }

    /// The pointer moved during a drag: `true` when the width changed.
    pub fn drag_to(&mut self, x: f32) -> bool {
        let Some(r) = self.resize.as_mut() else {
            return false;
        };
        let next = clamp_width((r.start_width + x - r.start_x).round());
        let changed = next != r.width;
        r.width = next;
        changed
    }

    /// The drag ended: the width to keep, if there was a drag.
    pub fn end_resize(&mut self) -> Option<f32> {
        let r = self.resize.take()?;
        self.width = r.width;
        Some(r.width)
    }
}

impl Shell {
    /// The sidebar in its frame, with the resize handle; `None` when closed.
    pub fn sidebar_framed(
        &mut self,
        content: impl FnOnce(&mut Self, f32, &mut Window, &mut Context<Self>) -> AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let layout = self.sidebar.layout(Instant::now())?;
        if layout.animating {
            window.request_animation_frame();
        }
        let p = &Ui::get(cx).palette;
        let (hover, active) = (p.c("interactive-border/80"), p.c("interactive-border"));
        let resizing = self.sidebar.resizing();
        let open = self.sidebar.open;
        let inner = content(self, layout.width, window, cx);
        Some(
            div()
                .relative()
                .h_full()
                .flex_none()
                .w(px(layout.width))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(layout.offset))
                        .w(px(layout.width))
                        .flex()
                        .child(inner),
                )
                .when(open, |d| {
                    d.child(
                        div()
                            .id("sidebar-resize")
                            .absolute()
                            .right_0()
                            .top_0()
                            .h_full()
                            .w(px(3.))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .when(resizing, |d| d.bg(active))
                            .when(!resizing, |d| d.hover(move |s| s.bg(hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, cx| {
                                    this.sidebar.start_resize(f32::from(e.position.x));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    /// The pointer moved anywhere in the window.
    pub fn sidebar_drag(&mut self, x: f32, cx: &mut Context<Self>) {
        if self.sidebar.drag_to(x) {
            cx.notify();
        }
    }

    /// The button came up anywhere in the window: keep the dragged width.
    pub fn sidebar_drop(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.end_resize().is_some() {
            self.persist
                .save_prefs(self.ask_before_delete, Some(self.sidebar.width));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_is_clamped_and_kept_after_a_drag() {
        let mut f = SidebarFrame::new(Some(900.));
        assert_eq!(f.width, MAX_WIDTH);
        f.width = 300.;
        f.start_resize(300.);
        assert!(f.drag_to(350.));
        assert!(!f.drag_to(350.));
        f.drag_to(0.);
        assert_eq!(f.layout(Instant::now()).unwrap().width, MIN_WIDTH);
        f.drag_to(360.);
        assert_eq!(f.end_resize(), Some(360.));
        assert_eq!(f.width, 360.);
        assert_eq!(f.end_resize(), None);
    }

    #[test]
    fn closing_slides_out_then_lets_go_of_the_width() {
        let mut f = SidebarFrame::new(None);
        let t = Instant::now();
        assert_eq!(f.layout(t).unwrap().offset, 0.);
        f.toggle(t);
        let mid = f.layout(t + Duration::from_millis(100)).unwrap();
        assert!(mid.animating && mid.width == MIN_WIDTH && mid.offset < 0.);
        assert!(f.layout(t + Duration::from_millis(250)).is_none());
        f.toggle(t + Duration::from_millis(300));
        let opening = f.layout(t + Duration::from_millis(300)).unwrap();
        assert_eq!(opening.offset, -MIN_WIDTH);
        assert_eq!(f.layout(t + Duration::from_millis(600)).unwrap().offset, 0.);
    }
}
