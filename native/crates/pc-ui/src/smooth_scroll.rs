//! Eased wheel scrolling. A mouse wheel reports whole lines, and GPUI moves a scroll area by
//! each step at once, which reads as jumping. Chrome (and so Electron) animates each notch
//! instead: about 100 px on Windows, eased out. Touchpads report exact pixels many times a
//! second and already move smoothly, so they pass through untouched.
//!
//! [`layer`] goes first inside a scroll area's (non-scrolling) wrapper: it takes line-based
//! wheel steps over that area in the capture phase and hands them to its [`WheelTarget`], so
//! menus and overlays drawn above still scroll themselves.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, DispatchPhase, HitboxBehavior, IntoElement, ScrollDelta, ScrollEvent, ScrollHandle,
    Styled, Window, canvas, point, px,
};

/// Pixels per wheel line: Chrome on Windows scrolls 100 px for a notch of three lines.
pub const LINE_PIXELS: f32 = 100. / 3.;
/// How long one notch takes to land.
pub const WHEEL_DURATION: Duration = Duration::from_millis(200);

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

/// A scroll in flight: `total` pixels over `duration`, eased out. Another step during one adds
/// to what is left of it, so fast notches build up speed instead of stuttering.
#[derive(Debug, Clone, Copy)]
pub struct Glide {
    start: Instant,
    total: f32,
    applied: f32,
    duration: Duration,
}

impl Glide {
    pub fn new(previous: Option<Glide>, distance: f32, now: Instant, duration: Duration) -> Self {
        let left = previous.map_or(0., |g| g.total - g.applied);
        Self {
            start: now,
            total: left + distance,
            applied: 0.,
            duration,
        }
    }

    /// The pixels to scroll this frame, and whether more frames follow.
    pub fn advance(&mut self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32()
            / self.duration.as_secs_f32().max(f32::EPSILON))
        .min(1.);
        let target = self.total * ease_out(t);
        let delta = target - self.applied;
        self.applied = target;
        (delta, t < 1.)
    }
}

/// The scroll distance (positive is down) of a line-based wheel step; `None` for exact
/// (touchpad) deltas and horizontal-only steps.
pub fn wheel_distance(delta: &ScrollDelta) -> Option<f32> {
    match delta {
        ScrollDelta::Lines(lines) if lines.y != 0. => Some(-lines.y * LINE_PIXELS),
        _ => None,
    }
}

/// Told each wheel step's distance.
pub type WheelCallback = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// Where eased steps go.
#[derive(Clone)]
pub enum WheelTarget {
    /// A div scrolled through this handle; the layer animates it.
    Handle(ScrollHandle, SmoothScroll),
    /// The owner animates (it is told each step's distance).
    Callback(WheelCallback),
}

/// A handle's glide in flight.
#[derive(Clone, Default)]
pub struct SmoothScroll(Rc<RefCell<Option<Glide>>>);

impl SmoothScroll {
    /// Whether a glide is still moving.
    pub fn animating(&self) -> bool {
        self.0.borrow().is_some()
    }
}

fn step_handle(handle: &ScrollHandle, state: &SmoothScroll, window: &mut Window) {
    let mut glide = state.0.borrow_mut();
    let Some(g) = glide.as_mut() else {
        return;
    };
    let (delta, more) = g.advance(Instant::now());
    if delta != 0. {
        let offset = handle.offset();
        let max = handle.max_offset().y;
        let y = (offset.y - px(delta)).clamp(-max, px(0.));
        if y == offset.y && delta.abs() > 0. {
            // At an end: nothing left to move.
            *glide = None;
            return;
        }
        handle.set_offset(point(offset.x, y));
    }
    if more {
        window.request_animation_frame();
    } else {
        *glide = None;
    }
}

/// The intercepting layer: absolutely positioned over the whole area, painted first.
pub fn layer(target: WheelTarget) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            if let WheelTarget::Handle(handle, state) = &target {
                step_handle(handle, state, window);
            }
            let target = target.clone();
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let Some(distance) = wheel_distance(&e.delta) else {
                    return;
                };
                cx.stop_propagation();
                match &target {
                    WheelTarget::Handle(_, state) => {
                        let mut glide = state.0.borrow_mut();
                        *glide = Some(Glide::new(
                            glide.take(),
                            distance,
                            Instant::now(),
                            WHEEL_DURATION,
                        ));
                        drop(glide);
                        window.refresh();
                    }
                    WheelTarget::Callback(f) => f(distance, window, cx),
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notch_eases_out_and_lands_exactly() {
        let t0 = Instant::now();
        let mut g = Glide::new(None, 100., t0, WHEEL_DURATION);
        let (first, more) = g.advance(t0 + Duration::from_millis(50));
        assert!(more && first > 50., "eased out: most of it early ({first})");
        let (rest, more) = g.advance(t0 + Duration::from_millis(400));
        assert!(!more);
        assert!((first + rest - 100.).abs() < 1e-3);
    }

    #[test]
    fn steps_during_a_glide_add_up() {
        let t0 = Instant::now();
        let mut g = Glide::new(None, 100., t0, WHEEL_DURATION);
        g.advance(t0 + Duration::from_millis(100));
        let mut g2 = Glide::new(
            Some(g),
            100.,
            t0 + Duration::from_millis(100),
            WHEEL_DURATION,
        );
        let (d, _) = g2.advance(t0 + Duration::from_secs(1));
        assert!(d > 100. && d < 200.);
    }

    #[test]
    fn only_wheel_lines_are_taken() {
        assert_eq!(
            wheel_distance(&ScrollDelta::Lines(point(0., -3.))),
            Some(100.)
        );
        assert_eq!(wheel_distance(&ScrollDelta::Lines(point(1., 0.))), None);
        assert_eq!(
            wheel_distance(&ScrollDelta::Pixels(point(px(0.), px(-12.)))),
            None
        );
    }
}
