//! Hover colours that fade, as React's `transition-colors` (150 ms,
//! `cubic-bezier(0.4, 0, 0.2, 1)`) does. GPUI's `.hover()` style switches at once, which
//! reads as twitchy when the pointer sweeps across a list or a toolbar.
//!
//! [`track`] keeps a hover state per element id (`Window::use_keyed_state`, so stateless
//! components can use it) and returns how far toward "hovered" the element is. Callers blend
//! their rest and hover colours with [`HoverFade::mix`] and attach [`HoverFade::listen`].
//! Frames are asked for only while a fade runs.

use std::time::{Duration, Instant};

use gpui_kit::{App, ElementId, Entity, Hsla, StatefulInteractiveElement, Window};

use crate::motion::curve;

pub const DURATION: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct Hover {
    on: bool,
    /// When `on` last changed, and the progress at that moment.
    changed: Option<(Instant, f32)>,
}

impl Hover {
    /// Progress toward hovered, `0..=1`, and whether it is still moving.
    pub fn at(&self, now: Instant) -> (f32, bool) {
        let target = if self.on { 1. } else { 0. };
        let Some((at, from)) = self.changed else {
            return (target, false);
        };
        let t = now.saturating_duration_since(at).as_secs_f32() / DURATION.as_secs_f32();
        if t >= 1. {
            return (target, false);
        }
        (from + (target - from) * curve::TW_DEFAULT.ease(t), true)
    }

    pub fn set(&mut self, on: bool, now: Instant) {
        if on == self.on {
            return;
        }
        let (current, _) = self.at(now);
        self.on = on;
        self.changed = Some((now, current));
    }
}

/// One element's hover this frame.
#[derive(Clone)]
pub struct HoverFade {
    state: Entity<Hover>,
    /// Progress toward hovered, `0..=1`.
    pub t: f32,
}

/// The hover of the element `id` (unique among its siblings) this frame.
pub fn track(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> HoverFade {
    let id: ElementId = id.into();
    let state = window.use_keyed_state(
        ElementId::NamedChild(std::sync::Arc::new(id), "hover-fade".into()),
        cx,
        |_, _| Hover::default(),
    );
    let (t, moving) = state.read(cx).at(Instant::now());
    if moving {
        window.request_animation_frame();
    }
    HoverFade { state, t }
}

impl HoverFade {
    /// Blend from `rest` to `hover` by the current progress.
    pub fn mix(&self, rest: Hsla, hover: Hsla) -> Hsla {
        lerp(rest, hover, self.t)
    }

    /// Update the fade as the pointer enters and leaves `el`.
    pub fn listen<E: StatefulInteractiveElement>(&self, el: E) -> E {
        let state = self.state.clone();
        el.on_hover(move |hovered, _, cx| {
            state.update(cx, |s, cx| {
                s.set(*hovered, Instant::now());
                cx.notify();
            });
        })
    }
}

/// Blend two colours in RGB with alpha, as CSS transitions do. A fully transparent end takes
/// the other end's colour, so a fade from nothing doesn't pass through grey.
pub fn lerp(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0. {
        return a;
    }
    if t >= 1. {
        return b;
    }
    let (ra, rb) = (a.to_rgb(), b.to_rgb());
    let (ra, rb) = match (a.a == 0., b.a == 0.) {
        (true, false) => (gpui_kit::Rgba { a: 0., ..rb }, rb),
        (false, true) => (ra, gpui_kit::Rgba { a: 0., ..ra }),
        _ => (ra, rb),
    };
    let m = |x: f32, y: f32| x + (y - x) * t;
    gpui_kit::Rgba {
        r: m(ra.r, rb.r),
        g: m(ra.g, rb.g),
        b: m(ra.b, rb.b),
        a: m(ra.a, rb.a),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_in_and_reverses_from_where_it_is() {
        let t0 = Instant::now();
        let mut h = Hover::default();
        assert_eq!(h.at(t0), (0., false));
        h.set(true, t0);
        let (mid, moving) = h.at(t0 + Duration::from_millis(75));
        assert!(moving && mid > 0.3 && mid < 1.);
        h.set(false, t0 + Duration::from_millis(75));
        let (back, _) = h.at(t0 + Duration::from_millis(76));
        assert!((back - mid).abs() < 0.05, "no jump on reversal");
        assert_eq!(h.at(t0 + Duration::from_millis(400)), (0., false));
    }

    #[test]
    fn transparent_ends_keep_the_hue() {
        let red = gpui_kit::hsla(0., 1., 0.5, 1.);
        let half = lerp(gpui_kit::transparent_black(), red, 0.5).to_rgb();
        assert!((half.r - 1.).abs() < 1e-3 && half.g < 1e-3 && (half.a - 0.5).abs() < 1e-3);
    }
}
