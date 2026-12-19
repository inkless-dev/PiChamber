//! Window bounds persistence rules (`main.mjs`: `readWindowState`,
//! `clampWindowBoundsToVisibleWorkArea`, `writeWindowState`,
//! `debounceWindowStatePersist`, `createBrowserWindow`) as pure functions.
//!
//! The shell supplies the display list and the live window geometry, writes
//! the returned [`WindowState`] wherever the app keeps `desktopWindowState`,
//! and creates the window with the [`Placement`] this module computes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Smallest size a live window may shrink to (`MIN_WINDOW_*`).
pub const MIN_WINDOW_WIDTH: i32 = 800;
pub const MIN_WINDOW_HEIGHT: i32 = 520;
/// Smallest size restored from saved state (`MIN_RESTORE_WINDOW_*`); a saved
/// window narrower than this opens at this size instead.
pub const MIN_RESTORE_WIDTH: i32 = 900;
pub const MIN_RESTORE_HEIGHT: i32 = 560;
/// Size of a main window with nothing saved.
pub const DEFAULT_WIDTH: i32 = 1280;
pub const DEFAULT_HEIGHT: i32 = 800;
/// Mini-chat window (never restored from saved state).
pub const MINI_CHAT_WIDTH: i32 = 520;
pub const MINI_CHAT_HEIGHT: i32 = 760;
pub const MINI_CHAT_MIN_WIDTH: i32 = 360;
pub const MINI_CHAT_MIN_HEIGHT: i32 = 480;
/// Quiet period before a move/resize is written (`setTimeout(…, 300)`).
pub const PERSIST_DEBOUNCE_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    fn intersection_area(&self, other: &Rect) -> i64 {
        let w = self.right().min(other.right()) - i64::from(self.x.max(other.x));
        let h = self.bottom().min(other.bottom()) - i64::from(self.y.max(other.y));
        if w > 0 && h > 0 {
            w.saturating_mul(h)
        } else {
            0
        }
    }

    /// Squared distance from the centre of `other` to this rect (0 when inside);
    /// used to pick the closest display when none overlaps.
    fn distance_sq_to(&self, other: &Rect) -> i64 {
        let cx = other.center_x();
        let cy = other.center_y();
        let dx = (i64::from(self.x) - cx).max(0).max(cx - self.right());
        let dy = (i64::from(self.y) - cy).max(0).max(cy - self.bottom());
        dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
    }

    fn center_x(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width) / 2
    }

    fn center_y(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height) / 2
    }
}

/// One attached display. Only the work area (screen minus taskbar/dock) is
/// used for placement, as in Electron's `display.workArea`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub work_area: Rect,
    pub primary: bool,
}

/// `desktopWindowState`. Numbers may be floats on disk; they are rounded on
/// restore. Missing fields are tolerated: only `width`/`height` are required
/// for the state to be used at all.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowState {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub maximized: bool,
    pub fullscreen: bool,
}

impl WindowState {
    /// Read a stored JSON value, tolerating junk: anything that is not an
    /// object (or has non-numeric fields) yields `None`, never a panic.
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let number = |key: &str| object.get(key).and_then(Value::as_f64);
        Some(Self {
            x: number("x"),
            y: number("y"),
            width: number("width"),
            height: number("height"),
            maximized: object.get("maximized").and_then(Value::as_bool) == Some(true),
            fullscreen: object.get("fullscreen").and_then(Value::as_bool) == Some(true),
        })
    }

    /// `writeWindowState`: what to store for a window currently at `bounds`.
    /// Width and height are floored at the live minimum. Electron reports the
    /// maximised rectangle while maximised, and the app stores exactly that
    /// (the shell may pass the pre-maximise bounds instead to restore a
    /// smaller window after un-maximising; that is an improvement, not parity).
    pub fn capture(bounds: Rect, maximized: bool, fullscreen: bool) -> Self {
        Self {
            x: Some(f64::from(bounds.x)),
            y: Some(f64::from(bounds.y)),
            width: Some(f64::from(bounds.width.max(MIN_WINDOW_WIDTH))),
            height: Some(f64::from(bounds.height.max(MIN_WINDOW_HEIGHT))),
            maximized,
            fullscreen,
        }
    }
}

/// How to create a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// `None` lets the OS choose the position.
    pub position: Option<(i32, i32)>,
    pub width: i32,
    pub height: i32,
    pub min_width: i32,
    pub min_height: i32,
    /// Call `maximize()` after creating the window (saved `maximized`).
    pub maximize: bool,
}

/// Round like `Math.round` (ties toward +infinity) and saturate to `i32`.
fn js_round(value: f64) -> Option<i32> {
    if !value.is_finite() {
        return None;
    }
    let rounded = (value + 0.5).floor();
    Some(rounded.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
}

/// `screen.getDisplayMatching`: the display with the largest overlap, else
/// the nearest one, else the primary.
fn display_matching(rect: &Rect, displays: &[Display]) -> Option<Display> {
    let best = displays
        .iter()
        .map(|d| (rect.intersection_area(&d.work_area), d))
        .filter(|(area, _)| *area > 0)
        .fold(None::<(i64, &Display)>, |acc, (area, d)| match acc {
            Some((best, _)) if best >= area => acc,
            _ => Some((area, d)),
        });
    if let Some((_, display)) = best {
        return Some(*display);
    }
    displays
        .iter()
        .min_by_key(|d| d.work_area.distance_sq_to(rect))
        .copied()
        .or_else(|| displays.iter().find(|d| d.primary).copied())
}

/// Bounds clamped for restoring: `clampWindowBoundsToVisibleWorkArea`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClampedBounds {
    pub position: Option<(i32, i32)>,
    pub width: i32,
    pub height: i32,
}

/// Clamp saved bounds into the work area of the matching display.
///
/// - Width/height are floored at the restore minimum (900x560), then capped at
///   that display's work area (but never below the live minimum 800x520).
/// - A window larger than the work area snaps to its origin; otherwise it is
///   moved the minimum distance to lie fully inside.
/// - Without a finite position only the size is returned.
/// - With no displays at all the (rounded) bounds are returned unchanged.
/// - A window saved on a display that is gone has no overlap with any
///   attached display and lands on the nearest one.
pub fn clamp_to_displays(saved: &WindowState, displays: &[Display]) -> ClampedBounds {
    let width = saved
        .width
        .and_then(js_round)
        .unwrap_or(0)
        .max(MIN_RESTORE_WIDTH);
    let height = saved
        .height
        .and_then(js_round)
        .unwrap_or(0)
        .max(MIN_RESTORE_HEIGHT);
    let (Some(x), Some(y)) = (saved.x.and_then(js_round), saved.y.and_then(js_round)) else {
        return ClampedBounds {
            position: None,
            width,
            height,
        };
    };
    let rect = Rect::new(x, y, width, height);
    let Some(display) = display_matching(&rect, displays) else {
        return ClampedBounds {
            position: Some((x, y)),
            width,
            height,
        };
    };
    let work = display.work_area;
    let clamped_width = width.min(MIN_WINDOW_WIDTH.max(work.width));
    let clamped_height = height.min(MIN_WINDOW_HEIGHT.max(work.height));
    let max_x = work
        .x
        .saturating_add(work.width)
        .saturating_sub(clamped_width);
    let max_y = work
        .y
        .saturating_add(work.height)
        .saturating_sub(clamped_height);
    let place = |value: i32, origin: i32, max: i32, size: i32, extent: i32| {
        if size >= extent {
            origin
        } else {
            value.max(origin).min(max)
        }
    };
    ClampedBounds {
        position: Some((
            place(x, work.x, max_x, clamped_width, work.width),
            place(y, work.y, max_y, clamped_height, work.height),
        )),
        width: clamped_width,
        height: clamped_height,
    }
}

/// Placement for the main window. `saved` is the stored state, if any.
/// Saved state is used only when it carries numeric `width` and `height`;
/// otherwise the window opens at 1280x800 wherever the OS puts it.
pub fn main_window_placement(saved: Option<&WindowState>, displays: &[Display]) -> Placement {
    let usable = saved.filter(|s| s.width.is_some() && s.height.is_some());
    match usable {
        Some(state) => {
            let bounds = clamp_to_displays(state, displays);
            Placement {
                position: bounds.position,
                width: bounds.width,
                height: bounds.height,
                min_width: MIN_WINDOW_WIDTH,
                min_height: MIN_WINDOW_HEIGHT,
                maximize: state.maximized,
            }
        }
        None => Placement {
            position: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            min_width: MIN_WINDOW_WIDTH,
            min_height: MIN_WINDOW_HEIGHT,
            maximize: false,
        },
    }
}

/// Placement for the mini-chat window: fixed size, OS position, never saved.
pub fn mini_chat_placement() -> Placement {
    Placement {
        position: None,
        width: MINI_CHAT_WIDTH,
        height: MINI_CHAT_HEIGHT,
        min_width: MINI_CHAT_MIN_WIDTH,
        min_height: MINI_CHAT_MIN_HEIGHT,
        maximize: false,
    }
}

/// Revision bookkeeping behind `debounceWindowStatePersist`: every geometry
/// event bumps a per-window revision, and a pending write only runs if its
/// revision is still current when the timer fires.
#[derive(Debug, Default)]
pub struct PersistDebouncer {
    revisions: HashMap<String, u64>,
}

/// What the shell should do after reporting a geometry event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistPlan {
    pub revision: u64,
    /// Write now (close/minimise/maximise-button paths) instead of after
    /// [`PERSIST_DEBOUNCE_MS`].
    pub immediate: bool,
}

impl PersistDebouncer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a move/resize/maximise (`immediate = false`) or a close/minimise
    /// (`true`) for window `key`. Cancels any older pending write by making
    /// its revision stale.
    pub fn request(&mut self, key: &str, immediate: bool) -> PersistPlan {
        let revision = self.revisions.entry(key.to_owned()).or_insert(0);
        *revision += 1;
        PersistPlan {
            revision: *revision,
            immediate,
        }
    }

    /// Call when the timer fires: true when this revision should write.
    pub fn is_current(&self, key: &str, revision: u64) -> bool {
        self.revisions.get(key) == Some(&revision)
    }

    /// Forget a closed window.
    pub fn forget(&mut self, key: &str) {
        self.revisions.remove(key);
    }
}

// ---------------------------------------------------------------------------
// Minimise/close-to-tray settings (`desktop-window-behavior.mjs`).
// ---------------------------------------------------------------------------

/// Tray window behaviour only exists on Windows and Linux; macOS keeps its
/// dock/menu-bar model.
pub fn is_tray_window_behavior_supported(platform: &str) -> bool {
    matches!(platform, "win32" | "linux" | "windows")
}

/// `desktopMinimizeToTrayEnabled === true`; absent means off.
pub fn minimize_to_tray_enabled(settings: &Value) -> bool {
    settings
        .get("desktopMinimizeToTrayEnabled")
        .and_then(Value::as_bool)
        == Some(true)
}

/// `desktopCloseToTrayEnabled`, falling back to the legacy combined
/// `desktopMinimizeToTrayEnabled`, defaulting to on for new installs.
pub fn close_to_tray_enabled(settings: &Value) -> bool {
    settings
        .get("desktopCloseToTrayEnabled")
        .and_then(Value::as_bool)
        .or_else(|| {
            settings
                .get("desktopMinimizeToTrayEnabled")
                .and_then(Value::as_bool)
        })
        .unwrap_or(true)
}

#[cfg(test)]
mod tests;
