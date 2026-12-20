//! Keyboard scrolling of the transcript. React's chat viewport is focusable (`tabIndex=0`,
//! focused by a click that doesn't land on a control), so the browser scrolls it: arrows by
//! 40 px, Page Up/Down and Space by 87.5% of the viewport, Home and End to the ends, all
//! animated. Arrow Up, Page Up and Home release auto-follow (`isReleaseKey`); reaching the
//! end resumes it.

use std::time::{Duration, Instant};

use gpui_kit::{Context, FocusHandle, Focusable, Keystroke, ListOffset, Window, px};

use crate::shell::Shell;

/// Chrome's line step.
const LINE: f32 = 40.;
/// Chrome's `kFractionToStepWhenPaging`.
const PAGE_FRACTION: f32 = 0.875;
const DURATION: Duration = Duration::from_millis(150);

/// What a key does to the transcript.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Scroll by this many pixels (negative is up).
    By(f32),
    Top,
    End,
}

/// The transcript's reading of a key, `None` if it isn't a scrolling key.
pub fn step(ks: &Keystroke, viewport: f32) -> Option<Step> {
    let m = &ks.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let page = (viewport * PAGE_FRACTION).max(LINE);
    Some(match (ks.key.as_str(), m.shift) {
        ("up", false) => Step::By(-LINE),
        ("down", false) => Step::By(LINE),
        ("pageup", false) | ("space", true) => Step::By(-page),
        ("pagedown", false) | ("space", false) => Step::By(page),
        ("home", false) => Step::Top,
        ("end", false) => Step::End,
        _ => return None,
    })
}

/// A keyboard scroll in flight: `total` pixels over [`DURATION`], eased out. A key pressed
/// during one adds to what is left of it.
#[derive(Debug, Clone, Copy)]
pub struct Glide {
    start: Instant,
    total: f32,
    applied: f32,
}

fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

impl Glide {
    pub fn new(previous: Option<Glide>, distance: f32, now: Instant) -> Self {
        let left = previous.map_or(0., |g| g.total - g.applied);
        Self {
            start: now,
            total: left + distance,
            applied: 0.,
        }
    }

    /// The pixels to scroll this frame, and whether more frames follow.
    pub fn advance(&mut self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / DURATION.as_secs_f32())
            .min(1.);
        let target = self.total * ease_out(t);
        let delta = target - self.applied;
        self.applied = target;
        (delta, t < 1.)
    }
}

impl Shell {
    /// A click in the transcript focuses it, unless focus went somewhere else than the
    /// composer (a field inside a row).
    pub fn transcript_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let composer: FocusHandle = self.composer.read(cx).focus_handle(cx);
        let take = match window.focused(cx) {
            None => true,
            Some(f) => f == composer || f == self.focus,
        };
        if take {
            self.transcript_focus.focus(window, cx);
        }
    }

    /// A key while the transcript has focus: `true` when it scrolled.
    pub fn transcript_key(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let list = self.timeline.list.clone();
        let viewport = f32::from(list.viewport_bounds().size.height);
        let Some(step) = step(ks, viewport) else {
            return false;
        };
        self.timeline.scroll.mark();
        match step {
            Step::By(distance) => {
                // The next render moves it (and asks for the frames after).
                self.glide = Some(Glide::new(self.glide, distance, std::time::Instant::now()));
            }
            Step::Top => {
                self.glide = None;
                list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            }
            Step::End => {
                self.glide = None;
                self.jump_to_latest(cx);
            }
        }
        cx.notify();
        true
    }

    /// Render-time: move the transcript by this frame's share of a keyboard scroll.
    pub fn glide_frame(&mut self, window: &mut Window) {
        let Some(glide) = self.glide.as_mut() else {
            return;
        };
        let (delta, more) = glide.advance(std::time::Instant::now());
        if delta != 0. {
            self.timeline.list.scroll_by(px(delta));
            self.timeline.scroll.mark();
        }
        if more {
            window.request_animation_frame();
        } else {
            self.glide = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).expect("keystroke")
    }

    #[test]
    fn keys_map_like_the_browser() {
        assert_eq!(step(&ks("up"), 800.), Some(Step::By(-40.)));
        assert_eq!(step(&ks("pagedown"), 800.), Some(Step::By(700.)));
        assert_eq!(step(&ks("space"), 800.), Some(Step::By(700.)));
        assert_eq!(step(&ks("shift-space"), 800.), Some(Step::By(-700.)));
        assert_eq!(step(&ks("home"), 800.), Some(Step::Top));
        assert_eq!(step(&ks("end"), 800.), Some(Step::End));
        assert_eq!(step(&ks("ctrl-end"), 800.), None);
        assert_eq!(step(&ks("a"), 800.), None);
    }

    #[test]
    fn a_glide_covers_the_distance_and_stacks() {
        let t = Instant::now();
        let mut g = Glide::new(None, 100., t);
        let (a, more) = g.advance(t + Duration::from_millis(50));
        assert!(more && a > 50. && a < 100.);
        let g2 = Glide::new(Some(g), 40., t + Duration::from_millis(50));
        let mut g2 = g2;
        let (rest, more) = g2.advance(t + Duration::from_millis(300));
        assert!(!more);
        assert!((a + rest - 140.).abs() < 0.01);
    }
}
