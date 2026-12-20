//! `WorkingMark`: the agent's 3x3 pixel grid, the one "in progress" signal.
//!
//! A chevron wavefront driving right: each cell runs `pixel-on` (opacity 0.15 → 1 → 0.15,
//! `ease-in-out`) on a 650 ms cycle, delayed by `(column + |row - 1|) * 90` ms, so two fronts
//! are always in flight. `sm` is the 11 px grid (3 px cells, 1 px gaps), `md` the 15 px one
//! (4 px cells, 1.5 px gaps). The colour is the text colour, passed in.
//!
//! Frames are asked for only while it is drawn, so a hidden mark costs nothing.

use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, Hsla, IntoElement, ParentElement, RenderOnce, Styled, Window, div, px};

/// `GRID_CYCLE_MS`.
const CYCLE_MS: f32 = 650.;

/// One clock for every mark, so marks drawn side by side stay in step.
fn clock() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// `pixel-on` at `ms` after the cell's delay: below zero the delay has not run yet and the
/// cell keeps its base opacity.
fn opacity(ms: f32) -> f32 {
    if ms < 0. {
        return 0.15;
    }
    let t = (ms % CYCLE_MS) / CYCLE_MS;
    let ease = crate::motion::CubicBezier::new(0.42, 0., 0.58, 1.);
    // Each keyframe segment is eased on its own.
    let (from, to, x) = if t < 0.5 {
        (0.15, 1., t * 2.)
    } else {
        (1., 0.15, (t - 0.5) * 2.)
    };
    from + (to - from) * ease.ease(x)
}

#[derive(IntoElement)]
pub struct WorkingMark {
    small: bool,
    color: Hsla,
    /// The box it sits in (the icon size it replaces); the grid is centred.
    box_size: Option<f32>,
}

impl WorkingMark {
    /// The `md` grid in `color`.
    pub fn new(color: Hsla) -> Self {
        Self {
            small: false,
            color,
            box_size: None,
        }
    }

    /// `size="sm"`.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// `className="size-*"`.
    pub fn box_size(mut self, size: f32) -> Self {
        self.box_size = Some(size);
        self
    }
}

impl RenderOnce for WorkingMark {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        window.request_animation_frame();
        let now = clock().elapsed().as_secs_f32() * 1000.;
        let (cell, gap) = if self.small { (3., 1.) } else { (4., 1.5) };
        let color = self.color;
        let rows = (0..3).map(|r: i32| {
            div()
                .flex()
                .gap(px(gap))
                .children((0..3).map(move |c: i32| {
                    let delay = ((c + (r - 1).abs()) * 90) as f32;
                    div()
                        .size(px(cell))
                        .rounded_full()
                        .bg(color)
                        .opacity(opacity(now - delay))
                }))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .when_some(self.box_size, |d, s| d.size(px(s)))
            .child(div().flex().flex_col().gap(px(gap)).children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_pulse_between_dim_and_full() {
        assert!((opacity(-1.) - 0.15).abs() < 1e-6);
        assert!((opacity(0.) - 0.15).abs() < 1e-6);
        assert!((opacity(325.) - 1.).abs() < 1e-4);
        assert!((opacity(650.) - 0.15).abs() < 1e-4);
        assert!(opacity(160.) > 0.15 && opacity(160.) < 1.);
    }
}
