//! Paced reveal of streaming assistant text with a word fade (OpenCode's Drip; the plan's
//! smoothness reference, `docs/plans/native/reference/opencode.md` §3). React snaps to the
//! store's text every frame and has no fade; this is the one place native intentionally moves
//! differently.
//!
//! One [`Drip`] per streaming text part. Each frame (and each timer wake) steps every active
//! drip; the timeline parses only `text[..shown]`. Bytes newly shown by an append fade in over
//! [`WORD_FADE`]: they are recorded as ink ranges in source coordinates and painted at reduced
//! opacity by `md_view`. Ink changes never change layout, so the virtual list is not spliced for
//! them.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::ops::Range;
use std::time::Instant;

use pc_stream::pacer::{Drip, Event, Origin, drip_step};

/// `WORD_FADE_S`: new words fade from transparent to opaque over this long.
pub const WORD_FADE: f64 = 0.18;

/// One part's pacing state.
struct Part {
    drip: Drip,
    /// The text the drip last saw (to tell appends from rewrites).
    text: String,
    /// Freshly revealed source ranges and when they appeared.
    ink: Vec<(Range<usize>, f64)>,
}

/// A part the timeline shows this frame.
pub struct Input<'a> {
    pub key: &'a str,
    pub text: &'a str,
    /// The message is streaming and this is its last text part.
    pub live: bool,
    /// Later content (another part) superseded this one mid-turn.
    pub superseded: bool,
}

/// What the owner must do after [`Reveal::step`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Schedule {
    /// Ink is fading: draw again next frame.
    pub animate: bool,
    /// Otherwise wake after this many seconds (the next word boundary).
    pub wake: Option<f64>,
}

pub struct Reveal {
    parts: HashMap<String, Part>,
    start: Instant,
    next_epoch: u64,
    /// Bumped whenever some part's shown length changes (re-parse needed).
    pub generation: u64,
}

impl Default for Reveal {
    fn default() -> Self {
        Self {
            parts: HashMap::new(),
            start: Instant::now(),
            next_epoch: 1,
            generation: 0,
        }
    }
}

impl Reveal {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn epoch(&mut self) -> NonZeroU64 {
        self.next_epoch += 1;
        NonZeroU64::new(self.next_epoch).unwrap_or(NonZeroU64::MIN)
    }

    /// Step every given part; parts not given are forgotten (they show in full).
    /// `instant`: reveal everything now (the user scrolled away from the tail).
    pub fn step<'a>(
        &mut self,
        inputs: impl IntoIterator<Item = Input<'a>>,
        instant: bool,
    ) -> Schedule {
        let now = self.now();
        let step_dt = drip_step(None);
        let mut seen: Vec<&str> = Vec::new();
        let mut schedule = Schedule::default();
        let mut changed = false;
        for input in inputs {
            let active = input.live || input.superseded || self.parts.contains_key(input.key);
            if !active {
                continue;
            }
            seen.push(input.key);
            if !self.parts.contains_key(input.key) {
                if !input.live {
                    continue;
                }
                let epoch = self.epoch();
                let origin = Origin::Append { epoch, prefix: 0 };
                let drip = Drip::new(input.text, true, origin, false, false, now);
                self.parts.insert(
                    input.key.to_string(),
                    Part {
                        drip,
                        text: input.text.to_string(),
                        ink: Vec::new(),
                    },
                );
                changed = true;
            }
            let Some(part) = self.parts.get_mut(input.key) else {
                continue;
            };
            let before = part.drip.shown();
            let appended = input.text.starts_with(part.text.as_str());
            if !appended {
                // A rewrite (canonical text, hydration): show it settled, no fade.
                part.drip = Drip::new(input.text, input.live, Origin::Snapshot, false, false, now);
                part.ink.clear();
            }
            if part.text.len() != input.text.len() || !appended {
                part.text.clear();
                part.text.push_str(input.text);
            }
            let fx = part.drip.advance(
                Event {
                    text: input.text,
                    live: input.live,
                    superseded: input.superseded,
                    instant,
                    coalesce: false,
                    now,
                    step_dt,
                },
                WORD_FADE,
                false,
            );
            let after = part.drip.shown();
            if after != before {
                changed = true;
            }
            if after > before && part.drip.has_live_ink() && !instant {
                part.ink.push((before..after, now));
            }
            part.ink.retain(|(_, at)| now - at < WORD_FADE);
            if instant {
                part.ink.clear();
            }
            if !part.ink.is_empty() {
                schedule.animate = true;
            }
            if let Some(w) = fx.next_wake {
                schedule.wake = Some(schedule.wake.map_or(w, |s: f64| s.min(w)));
            }
            if part.drip.shown() < part.text.len() && fx.next_wake.is_none() {
                // Behind without a boundary wake (e.g. draining): keep stepping each frame.
                schedule.animate = true;
            }
        }
        let before = self.parts.len();
        self.parts.retain(|key, part| {
            seen.contains(&key.as_str())
                && (part.drip.draining()
                    || !part.ink.is_empty()
                    || part.drip.shown() < part.text.len())
        });
        if changed || self.parts.len() != before {
            self.generation += 1;
        }
        schedule
    }

    /// Bytes of `key`'s text to lay out (all of it when the part isn't being paced).
    pub fn shown(&self, key: &str, len: usize) -> usize {
        self.parts.get(key).map_or(len, |p| p.drip.shown().min(len))
    }

    /// Fading source ranges of `key` with their current opacity.
    pub fn ink(&self, key: &str) -> Vec<(Range<usize>, f32)> {
        let Some(part) = self.parts.get(key) else {
            return Vec::new();
        };
        let now = self.now();
        part.ink
            .iter()
            .filter_map(|(range, at)| {
                let a = ((now - at) / WORD_FADE).clamp(0.0, 1.0) as f32;
                (a < 1.0).then(|| (range.clone(), a))
            })
            .collect()
    }

    /// Whether `key` is being paced or faded.
    pub fn tracks(&self, key: &str) -> bool {
        self.parts.contains_key(key)
    }

    /// Any part still pacing or fading (the turn's "working" state waits for it).
    pub fn active(&self) -> bool {
        !self.parts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live<'a>(key: &'a str, text: &'a str) -> Input<'a> {
        Input {
            key,
            text,
            live: true,
            superseded: false,
        }
    }

    #[test]
    fn a_live_part_starts_small_and_grows() {
        let mut r = Reveal::default();
        let text = "Hello there, this is a streaming reply that keeps going.";
        r.step([live("p", text)], false);
        let first = r.shown("p", text.len());
        assert!(first < text.len(), "{first}");
        assert!(first > 0);
    }

    #[test]
    fn instant_shows_everything_without_ink() {
        let mut r = Reveal::default();
        let text = "Hello there, this is a streaming reply that keeps going.";
        r.step([live("p", text)], false);
        r.step([live("p", text)], true);
        assert_eq!(r.shown("p", text.len()), text.len());
        assert!(r.ink("p").is_empty());
    }

    #[test]
    fn settled_parts_are_not_paced() {
        let mut r = Reveal::default();
        let input = Input {
            key: "p",
            text: "Already done.",
            live: false,
            superseded: false,
        };
        let s = r.step([input], false);
        assert_eq!(r.shown("p", 13), 13);
        assert_eq!(s, Schedule::default());
        assert!(!r.active());
    }

    #[test]
    fn a_rewrite_snaps_without_fading() {
        let mut r = Reveal::default();
        r.step([live("p", "First version of the text here.")], false);
        r.step([live("p", "Different text.")], false);
        assert!(r.ink("p").is_empty());
    }
}
