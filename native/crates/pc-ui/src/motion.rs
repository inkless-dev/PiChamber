//! PiChamber's motion vocabulary, taken from the React UI so the native app keeps its feel.
//!
//! Sources (packages/ui/src):
//! - Tailwind utility transitions: `transition` + `duration-150|200|300|500`, `ease-out`, `ease-in-out`.
//! - CSS: `--transition-fast: 150ms ease-in-out`, `height 0.25s cubic-bezier(0.38, 0.7, 0.125, 1)`,
//!   `padding-bottom 220ms cubic-bezier(0.33, 1, 0.68, 1)`, `opacity 0.2s ease-out`, `opacity 0.15s ease`.
//! - `motion` springs: `{ stiffness: 400, damping: 35 }` (mass 1) and `{ stiffness: 520, damping: 40, mass: 0.8 }`.
//!
//! GPUI's `SpringConfig` uses the same physical parameters as `motion` (k, c, m), so springs map 1:1.

use std::time::Duration;

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    /// Progress (y) at time fraction `t` in `[0, 1]`, solved like browsers do
    /// (Newton-Raphson with a bisection fallback).
    pub fn ease(&self, t: f32) -> f32 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        let s = self.solve_x(t);
        bezier(s, self.y1, self.y2)
    }

    fn solve_x(&self, x: f32) -> f32 {
        let mut s = x;
        for _ in 0..8 {
            let err = bezier(s, self.x1, self.x2) - x;
            if err.abs() < 1e-6 {
                return s;
            }
            let d = bezier_slope(s, self.x1, self.x2);
            if d.abs() < 1e-6 {
                break;
            }
            s -= err / d;
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        s = x;
        for _ in 0..32 {
            let v = bezier(s, self.x1, self.x2);
            if (v - x).abs() < 1e-6 {
                break;
            }
            if v < x {
                lo = s;
            } else {
                hi = s;
            }
            s = (lo + hi) / 2.0;
        }
        s
    }
}

fn bezier(s: f32, p1: f32, p2: f32) -> f32 {
    let inv = 1.0 - s;
    3.0 * inv * inv * s * p1 + 3.0 * inv * s * s * p2 + s * s * s
}

fn bezier_slope(s: f32, p1: f32, p2: f32) -> f32 {
    let inv = 1.0 - s;
    3.0 * inv * inv * p1 + 6.0 * inv * s * (p2 - p1) + 3.0 * s * s * (1.0 - p2)
}

/// Named timing functions. Tailwind classes and CSS keywords differ; both are used in the UI.
pub mod curve {
    use super::CubicBezier;
    /// Tailwind `transition` default and Tailwind `ease-in-out`.
    pub const TW_DEFAULT: CubicBezier = CubicBezier::new(0.4, 0.0, 0.2, 1.0);
    /// Tailwind `ease-out`.
    pub const TW_EASE_OUT: CubicBezier = CubicBezier::new(0.0, 0.0, 0.2, 1.0);
    /// Tailwind `ease-in`.
    pub const TW_EASE_IN: CubicBezier = CubicBezier::new(0.4, 0.0, 1.0, 1.0);
    /// CSS keyword `ease`.
    pub const CSS_EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);
    /// CSS keyword `ease-out`.
    pub const CSS_EASE_OUT: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
    /// CSS keyword `ease-in-out` (used by `--transition-fast`).
    pub const CSS_EASE_IN_OUT: CubicBezier = CubicBezier::new(0.42, 0.0, 0.58, 1.0);
    /// Disclosure/collapse height (`height 0.25s cubic-bezier(0.38, 0.7, 0.125, 1)`).
    pub const HEIGHT: CubicBezier = CubicBezier::new(0.38, 0.7, 0.125, 1.0);
    /// Composer padding (`padding-bottom 220ms cubic-bezier(0.33, 1, 0.68, 1)`).
    pub const PADDING: CubicBezier = CubicBezier::new(0.33, 1.0, 0.68, 1.0);
}

/// A duration + curve pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    pub duration: Duration,
    pub curve: CubicBezier,
}

impl Tween {
    pub const fn ms(ms: u64, curve: CubicBezier) -> Self {
        Self {
            duration: Duration::from_millis(ms),
            curve,
        }
    }
}

impl Tween {
    /// Eased progress `0..=1` after `elapsed`.
    pub fn at(&self, elapsed: Duration) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0);
        self.curve.ease(t)
    }
}

/// A CSS-style transition on an on/off state: `value` eases toward 1 when on and 0 when off,
/// starting from wherever it was when the state flipped (as a CSS transition reverses
/// mid-flight). The owner redraws while `animating`.
#[derive(Clone, Copy, Debug)]
pub struct Toggle {
    on: bool,
    tween: Tween,
    /// When the state last flipped, and the value it flipped from.
    from: Option<(std::time::Instant, f32)>,
}

impl Toggle {
    pub fn new(on: bool, tween: Tween) -> Self {
        Self {
            on,
            tween,
            from: None,
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Set the state; flipping starts a transition from the current value.
    pub fn set(&mut self, on: bool, now: std::time::Instant) {
        if on != self.on {
            let current = self.value(now);
            self.on = on;
            self.from = Some((now, current));
        }
    }

    /// The eased value at `now`.
    pub fn value(&self, now: std::time::Instant) -> f32 {
        let target = if self.on { 1.0 } else { 0.0 };
        match self.from {
            Some((at, start)) => {
                let k = self.tween.at(now.saturating_duration_since(at));
                start + (target - start) * k
            }
            None => target,
        }
    }

    pub fn animating(&self, now: std::time::Instant) -> bool {
        self.from
            .is_some_and(|(at, _)| now.saturating_duration_since(at) < self.tween.duration)
    }
}

/// Tween presets matching the React UI.
pub mod tween {
    use super::{Tween, curve};
    /// `transition duration-150` (the most common hover/colour transition).
    pub const FAST: Tween = Tween::ms(150, curve::TW_DEFAULT);
    /// `duration-150 ease-out`.
    pub const FAST_OUT: Tween = Tween::ms(150, curve::TW_EASE_OUT);
    /// `duration-200` (default curve).
    pub const BASE: Tween = Tween::ms(200, curve::TW_DEFAULT);
    /// `duration-200 ease-out`.
    pub const BASE_OUT: Tween = Tween::ms(200, curve::TW_EASE_OUT);
    /// `duration-300`.
    pub const SLOW: Tween = Tween::ms(300, curve::TW_DEFAULT);
    /// `--transition-fast: 150ms ease-in-out`.
    pub const CSS_FAST: Tween = Tween::ms(150, curve::CSS_EASE_IN_OUT);
    /// `opacity 0.2s ease-out` fades.
    pub const FADE: Tween = Tween::ms(200, curve::CSS_EASE_OUT);
    /// `opacity 0.15s ease` fades.
    pub const FADE_FAST: Tween = Tween::ms(150, curve::CSS_EASE);
    /// Disclosure height.
    pub const HEIGHT: Tween = Tween::ms(250, curve::HEIGHT);
    /// Composer padding.
    pub const PADDING: Tween = Tween::ms(220, curve::PADDING);
}

/// Spring parameters in `motion` / GPUI units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl Spring {
    pub const fn new(stiffness: f32, damping: f32, mass: f32) -> Self {
        Self {
            stiffness,
            damping,
            mass,
        }
    }

    /// Damping ratio; 1.0 is critical.
    pub fn damping_ratio(&self) -> f32 {
        self.damping / (2.0 * (self.stiffness * self.mass).sqrt())
    }

    pub fn to_gpui(self) -> gpui_kit::SpringConfig {
        gpui_kit::SpringConfig::new(self.stiffness, self.damping, self.mass)
    }
}

/// Spring presets matching the React UI.
pub mod spring {
    use super::Spring;
    /// `{ type: 'spring', stiffness: 400, damping: 35 }` (panels, drawers).
    pub const PANEL: Spring = Spring::new(400.0, 35.0, 1.0);
    /// `{ type: 'spring', stiffness: 520, damping: 40, mass: 0.8 }`.
    pub const SNAPPY: Spring = Spring::new(520.0, 40.0, 0.8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_reverses_from_its_current_value() {
        let t0 = std::time::Instant::now();
        let mut t = Toggle::new(false, tween::FAST);
        assert_eq!(t.value(t0), 0.0);
        t.set(true, t0);
        assert!(t.animating(t0));
        let mid = t.value(t0 + Duration::from_millis(75));
        assert!(mid > 0.2 && mid < 0.9, "{mid}");
        t.set(false, t0 + Duration::from_millis(75));
        assert!((t.value(t0 + Duration::from_millis(75)) - mid).abs() < 1e-6);
        assert_eq!(t.value(t0 + Duration::from_millis(300)), 0.0);
        assert!(!t.animating(t0 + Duration::from_millis(300)));
    }

    #[test]
    fn bezier_endpoints_and_linear() {
        let linear = CubicBezier::new(0.0, 0.0, 1.0, 1.0);
        for t in [0.0, 0.1, 0.5, 0.9, 1.0] {
            assert!((linear.ease(t) - t).abs() < 1e-4);
        }
        assert_eq!(curve::TW_DEFAULT.ease(0.0), 0.0);
        assert_eq!(curve::TW_DEFAULT.ease(1.0), 1.0);
    }

    #[test]
    fn bezier_matches_browser_values() {
        // Expected values from an independent 100-step bisection solve of the same curves.
        assert!((curve::TW_DEFAULT.ease(0.5) - 0.7756).abs() < 1e-4);
        assert!((curve::CSS_EASE.ease(0.25) - 0.4085).abs() < 1e-4);
    }

    #[test]
    fn springs_are_underdamped_like_motion() {
        assert!(spring::PANEL.damping_ratio() < 1.0);
        assert!(spring::SNAPPY.damping_ratio() < 1.0);
    }
}
