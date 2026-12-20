//! `OverlayScrollbar.tsx` on GPUI's Base scrollbar: a 6 px pill 4 px from the edge (min
//! 32 px long, the track inset 8 px at both ends), shown while scrolling and hidden 1 s after
//! the last scroll, fading over 200 ms; hovering or dragging holds it and darkens the thumb.
//!
//! [`install`] projects these on the Base theme, so every scrollbar the component library
//! draws (the composer's included) looks the same. [`UserIntent`] gives the chat's
//! `userIntentOnly`: the list's offset reaches the scrollbar only within a second of a wheel,
//! navigation key or drag, so tail-follow while streaming never shows it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{
    ScrollbarEntrance, ScrollbarHandle, ScrollbarMode, ScrollbarMotion, ScrollbarStyles,
};
use gpui_kit::{App, Bounds, Hsla, ListState, Pixels, Point, Rgba, Size, px};

/// `hideDelayMs`.
const HIDE_DELAY: Duration = Duration::from_millis(1000);
/// `.overlay-scrollbar { transition: opacity 0.2s ease }`.
const FADE: Duration = Duration::from_millis(200);
/// `USER_SCROLL_INTENT_WINDOW_MS`.
const INTENT_WINDOW: Duration = Duration::from_millis(1000);
/// `.overlay-scrollbar__thumb { width: 6px }`, `right: trackInset / 2`.
const THUMB_WIDTH: f32 = 6.;
const THUMB_INSET: f32 = 4.;
/// `minThumbSize`.
const MIN_THUMB: f32 = 32.;
/// `trackInset`: the thumb's travel stops this far from both ends.
pub const TRACK_INSET: f32 = 8.;

/// `--oc-scrollbar-thumb` / `-hover` (`oklch(0.32 0.03 50 / 0.4 | 0.6)` light,
/// `oklch(0.6 0.02 80 / 0.3 | 0.5)` dark) in sRGB, the resting one at the thumb's 0.8 opacity.
fn thumb_colors(dark: bool) -> (Hsla, Hsla) {
    let ((r, g, b), rest, hover) = if dark {
        ((135., 127., 115.), 0.3 * 0.8, 0.5)
    } else {
        ((64., 46., 37.), 0.4 * 0.8, 0.6)
    };
    let rgba = |a: f32| -> Hsla {
        Rgba {
            r: r / 255.,
            g: g / 255.,
            b: b / 255.,
            a,
        }
        .into()
    };
    (rgba(rest), rgba(hover))
}

/// Put the overlay scrollbar's look and timing on the Base theme. Call after
/// `component::Theme::sync_base`, which resets it.
pub fn install(dark: bool, cx: &mut App) {
    let (rest, hover) = thumb_colors(dark);
    let clear = gpui_kit::transparent_black();
    let motion = ScrollbarMotion::default()
        .with_idle(HIDE_DELAY)
        .with_enter(FADE)
        .with_exit(FADE)
        .with_expand(Duration::ZERO)
        .with_entrance(ScrollbarEntrance::Fade)
        .with_thumb_hover_entrance(ScrollbarEntrance::Fade);
    let thumb = |s: gpui_kit::base::ScrollbarThumbStyle, bg: Hsla| {
        s.bg(bg)
            .width(px(THUMB_WIDTH))
            .inset(px(THUMB_INSET))
            .radius(px(THUMB_WIDTH / 2.))
            .min_length(px(MIN_THUMB))
    };
    let styles = ScrollbarStyles::default()
        .track(|s| {
            s.bg(clear)
                .border_color(clear)
                .width(px(THUMB_WIDTH + 2. * THUMB_INSET))
        })
        .track_hover(|s| s.bg(clear).border_color(clear))
        .track_active(|s| s.bg(clear).border_color(clear))
        .thumb(|s| thumb(s, rest))
        .thumb_hover(|s| thumb(s, hover))
        .thumb_active(|s| thumb(s, hover));
    gpui_kit::base::Theme::global_mut(cx).scrollbar = gpui_kit::base::ScrollbarTheme::new()
        .with_mode(ScrollbarMode::Scrolling)
        .with_motion(motion)
        .with_styles(styles);
}

/// A list seen through `userIntentOnly`: [`UserIntent::mark`] on wheel, navigation keys and
/// drags; between those the scrollbar sees the offset it saw last, so it doesn't show.
#[derive(Clone)]
pub struct UserIntent {
    list: ListState,
    at: Rc<Cell<Option<Instant>>>,
    shown: Rc<Cell<Point<Pixels>>>,
}

impl UserIntent {
    pub fn new(list: ListState) -> Self {
        Self {
            list,
            at: Rc::default(),
            shown: Rc::default(),
        }
    }

    /// Follow another list (a session switch). The offset last shown stays, so the switch
    /// itself doesn't count as scrolling.
    pub fn set_list(&mut self, list: &ListState) {
        self.list = list.clone();
    }

    /// The user is scrolling.
    pub fn mark(&self) {
        self.at.set(Some(Instant::now()));
    }

    fn recent(&self) -> bool {
        self.at
            .get()
            .is_some_and(|at| at.elapsed() <= INTENT_WINDOW)
    }
}

impl ScrollbarHandle for UserIntent {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        if self.recent() || self.list.is_scrollbar_dragging() {
            self.shown.set(self.list.scroll_px_offset_for_scrollbar());
        }
        self.shown.get()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.mark();
        self.list.set_offset_from_scrollbar(offset);
        self.shown.set(offset);
    }

    fn content_size(&self) -> Size<Pixels> {
        self.list.viewport_bounds().size + self.list.max_offset_for_scrollbar().into()
    }

    fn start_drag(&self) {
        self.mark();
        self.list.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.list.scrollbar_drag_ended();
    }
}
