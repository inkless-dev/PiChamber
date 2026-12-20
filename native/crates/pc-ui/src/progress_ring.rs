//! `ContextProgressIcon`: an 18 px ring, a 3 px `interactive-border` track with the used share
//! drawn over it from 12 o'clock clockwise, round-capped, in the usage tone.

use std::f32::consts::{FRAC_PI_2, TAU};

use gpui_kit::{
    IntoElement, LineCap, PathBuilder, PathStyle, Pixels, Point, StrokeOptions, Styled, canvas,
    point, px,
};

use crate::Palette;

const SIZE: f32 = 18.;
const STROKE: f32 = 3.;

/// `clampContextPercent`: a whole percentage in 0..=100.
pub fn clamp_percent(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.;
    }
    value.round().clamp(0., 100.)
}

/// `resolveContextUsageTone` as the colour token it picks.
pub fn usage_tone(percent: f64) -> &'static str {
    if percent >= 90. {
        "status-error"
    } else if percent >= 75. {
        "status-warning"
    } else {
        "status-success"
    }
}

/// The ring for `percentage` (the unclamped value picks the tone, as in React).
pub fn context_ring(percentage: f64, p: &Palette) -> impl IntoElement + use<> {
    let track = p.c("interactive-border");
    let progress = p.c(usage_tone(percentage));
    let share = (clamp_percent(percentage) / 100.) as f32;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let r = (SIZE - STROKE) / 2.;
            if let Some(path) = circle(center, r) {
                window.paint_path(path, track);
            }
            if let Some(path) = arc(center, r, share) {
                window.paint_path(path, progress);
            }
        },
    )
    .size(px(SIZE))
    .flex_none()
}

fn stroke(cap: LineCap) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: STROKE,
        line_cap: cap,
        ..Default::default()
    }))
}

fn at(center: Point<Pixels>, r: f32, angle: f32) -> Point<Pixels> {
    point(
        center.x + px(r * angle.cos()),
        center.y + px(r * angle.sin()),
    )
}

/// A full circle as two half arcs.
fn circle(center: Point<Pixels>, r: f32) -> Option<gpui_kit::Path> {
    let mut b = stroke(LineCap::Butt);
    let radii = point(px(r), px(r));
    b.move_to(at(center, r, -FRAC_PI_2));
    b.arc_to(radii, px(0.), false, true, at(center, r, FRAC_PI_2));
    b.arc_to(radii, px(0.), false, true, at(center, r, -FRAC_PI_2));
    b.close();
    b.build().ok()
}

/// `share` of the circle from the top, clockwise. Nothing for an empty share.
fn arc(center: Point<Pixels>, r: f32, share: f32) -> Option<gpui_kit::Path> {
    if share <= 0. {
        return None;
    }
    if share >= 1. {
        return circle(center, r);
    }
    let mut b = stroke(LineCap::Round);
    let radii = point(px(r), px(r));
    let start = -FRAC_PI_2;
    let end = start + share * TAU;
    b.move_to(at(center, r, start));
    b.arc_to(radii, px(0.), share > 0.5, true, at(center, r, end));
    b.build().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_tones_like_react() {
        assert_eq!(clamp_percent(f64::NAN), 0.);
        assert_eq!(clamp_percent(42.4), 42.);
        assert_eq!(clamp_percent(250.), 100.);
        assert_eq!(usage_tone(74.9), "status-success");
        assert_eq!(usage_tone(75.), "status-warning");
        assert_eq!(usage_tone(90.), "status-error");
    }
}
