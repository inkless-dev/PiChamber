//! Reveal pacer ("Causal Adaptive Drip"): one continuous leaky-bucket state machine per streaming
//! text part. It turns bursty 17-60 ms server batches into a steady per-frame byte flow.
//!
//! Ported from OpenCode (Rune) `crates/session-view/src/line_reveal/drip.rs` (MIT, Copyright (c)
//! 2026 Anomaly). Times are seconds on a monotonic clock. Invariants:
//! - causal: `shown <= len` of the text that has arrived;
//! - monotonic: `shown` never decreases unless the text itself shrinks (a non-append change);
//! - Markdown-safe: `shown` always sits on a [`snap_stream_slice_with`] boundary while streaming.

use std::num::NonZeroU64;

use crate::snap::{initial_stream_seed, next_reveal_offset, snap_stream_slice_with};

/// Remaining buffer drains linearly over 90 ms once the turn ends.
pub const DRAIN: f64 = 0.09;
/// Main-thread freeze above which buffered bytes switch to draining.
pub const STALL_SNAP_SECS: f64 = 0.25;
/// Quiet pause after which a held partial table row is released.
pub const TABLE_HOLD_MAX_SECS: f64 = 0.18;
/// Per-step integration clamp while streaming.
pub const MAX_STREAM_DT: f64 = 0.14;
/// Longest sleep between word-boundary wakes.
pub const MAX_BOUNDARY_WAIT: f64 = 0.12;
/// Timers may fire this early; wakes add a margin so they land on or after their target.
pub const EARLY_WAKE_GUARD: f64 = 1e-4;
const WAKE_MARGIN: f64 = EARLY_WAKE_GUARD + 0.5e-4;
/// Covers the longest ink fade plus margin; longer armed spans are clock jumps.
pub const MAX_ARMED_SPAN: f64 = 0.45;
/// Coalesce (software renderer) mode reveals latest content at most this often (30 Hz).
pub const SOFTWARE_REVEAL_DT: f64 = 1.0 / 30.0;

/// Target cadence: the display rate clamped to 60-120 Hz (60 when unknown).
pub fn drip_step(hz: Option<f64>) -> f64 {
    let hz = hz
        .filter(|h| h.is_finite() && *h >= 30.0)
        .unwrap_or(60.0)
        .clamp(60.0, 120.0);
    1.0 / hz
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Streaming,
    /// Caught up to an incomplete trailing table row until `\n` arrives or `release_at`.
    HoldingTable {
        release_at: f64,
    },
    /// Superseded by later content: full length for one frame (so the tail fades), then `Done`.
    SupersededFlush {
        at: f64,
    },
    /// Turn ended (or stalled) with buffered bytes; drains over [`DRAIN`].
    Draining {
        started_at: f64,
        from: usize,
    },
    /// Every byte is laid out; the last words are still fading in.
    Inking {
        until: f64,
    },
    /// Stopped locally while the step is still open; more deltas may come. No wake.
    AwaitingEnd,
    Done,
}

/// Where the readable prefix came from. Only a verified append chain has a reveal boundary;
/// a replacement (snapshot) shows in full with no fade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    #[default]
    Snapshot,
    Append {
        epoch: NonZeroU64,
        prefix: usize,
    },
}

impl Origin {
    pub fn prefix(self, len: usize) -> usize {
        match self {
            Self::Snapshot => len,
            Self::Append { prefix, .. } => prefix,
        }
    }
}

/// One step's inputs.
#[derive(Clone, Copy, Debug)]
pub struct Event<'a> {
    /// The part's full text as received so far.
    pub text: &'a str,
    /// The message is still streaming.
    pub live: bool,
    /// Later content superseded this part mid-turn.
    pub superseded: bool,
    /// Reveal immediately (reduced motion, pacer off, offscreen).
    pub instant: bool,
    /// Software-renderer mode: latest content at <= 30 Hz, no fade or drain.
    pub coalesce: bool,
    pub now: f64,
    /// [`drip_step`] for the current display.
    pub step_dt: f64,
}

/// What the caller must do after a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effects {
    /// Notify the view: the visible length changed.
    pub shown_changed: bool,
    /// Arm one timer this many seconds from now (replacing any previous one).
    pub next_wake: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drip {
    pub phase: Phase,
    cursor: f64,
    rate: f64,
    arr_rate: f64,
    last_len: usize,
    last_arrival: f64,
    ema_batch_dt: f64,
    last_tick: f64,
    origin: Origin,
    shown: usize,
}

impl Drip {
    /// Start pacing a part. A part that isn't live, reduced motion, coalesce mode, or a large first
    /// chunk with no history (e.g. a reopened session) shows in full immediately.
    pub fn new(
        text: &str,
        live: bool,
        origin: Origin,
        reduced: bool,
        coalesce: bool,
        now: f64,
    ) -> Self {
        let len = text.len();
        let history = origin.prefix(len);
        let start = if !live || reduced || coalesce || (history == 0 && len > 256) {
            len
        } else if history > 0 {
            history
        } else {
            initial_stream_seed(text)
        };
        let init_rate = ((len as f64) / 0.08).clamp(90.0, 420.0);
        Self {
            phase: if live { Phase::Streaming } else { Phase::Done },
            cursor: start as f64,
            rate: init_rate,
            arr_rate: init_rate,
            last_len: len,
            last_arrival: now,
            ema_batch_dt: 0.065,
            last_tick: now,
            origin,
            shown: start,
        }
    }

    /// Bytes currently visible.
    pub fn shown(&self) -> usize {
        self.shown
    }

    /// Bytes received so far.
    pub fn len(&self) -> usize {
        self.last_len
    }

    pub fn is_empty(&self) -> bool {
        self.last_len == 0
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// Newly revealed words (past the append prefix) are on screen and may be fading.
    pub fn has_live_ink(&self) -> bool {
        matches!(self.origin, Origin::Append { prefix, .. } if self.shown > prefix)
    }

    /// Still revealing or fading: the turn's "working" state must wait for this to clear.
    pub fn draining(&self) -> bool {
        self.shown < self.last_len || matches!(self.phase, Phase::Inking { .. })
    }

    /// Whether `epoch` continues this drip's append lineage without shrinking.
    pub fn same_epoch(&self, epoch: NonZeroU64, len: usize) -> bool {
        matches!(self.origin, Origin::Append { epoch: current, .. } if current == epoch)
            && self.last_len <= len
    }

    /// Step with the word-fade ink tail: after the last byte lands, stay in `Inking` for `fade`
    /// seconds so the final words finish fading before the part is `Done`.
    pub fn advance(&mut self, ev: Event<'_>, fade: f64, open: bool) -> Effects {
        if ev.live || ev.superseded || ev.coalesce || fade <= 0.0 || ev.text.len() < self.last_len {
            return self.step(ev);
        }
        let now = ev.now;
        let until = match self.phase {
            Phase::Inking { .. } | Phase::AwaitingEnd if ev.text.len() > self.last_len => {
                self.phase = Phase::Draining {
                    started_at: now,
                    from: self.shown,
                };
                None
            }
            Phase::Inking { until } => Some(until),
            Phase::AwaitingEnd => Some(now),
            _ => None,
        };
        let mut fx = if until.is_some() {
            Effects::default()
        } else {
            self.step(ev)
        };
        if self.shown == self.last_len && self.has_live_ink() {
            let until = until.unwrap_or(now + fade);
            self.phase = if now < until {
                fx.next_wake = Some(until - now + WAKE_MARGIN);
                Phase::Inking { until }
            } else if open {
                Phase::AwaitingEnd
            } else {
                Phase::Done
            };
        }
        fx
    }

    /// One pacing step at `ev.now`.
    pub fn step(&mut self, ev: Event<'_>) -> Effects {
        let Event {
            text,
            live,
            superseded,
            instant,
            coalesce,
            now,
            step_dt,
        } = ev;
        let len = text.len();
        let was_behind = (matches!(self.phase, Phase::Streaming)
            && self.cursor < self.last_len as f64)
            || (matches!(self.phase, Phase::Draining { .. }) && self.shown < self.last_len);
        let stalled = was_behind && (now - self.last_tick) > STALL_SNAP_SECS;
        if instant || len < self.last_len {
            let shown_changed = self.shown != len;
            self.snap_to_end(len, now);
            self.phase = if live { Phase::Streaming } else { Phase::Done };
            return Effects {
                shown_changed,
                next_wake: None,
            };
        }
        if superseded {
            let shown_changed = self.shown < len;
            let hold_flush =
                !coalesce && matches!(self.phase, Phase::SupersededFlush { at } if now <= at);
            self.snap_to_end(len, now);
            if !coalesce && shown_changed {
                self.phase = Phase::SupersededFlush { at: now };
                return Effects {
                    shown_changed,
                    next_wake: Some(step_dt),
                };
            }
            if hold_flush {
                return Effects {
                    shown_changed,
                    next_wake: Some(step_dt),
                };
            }
            self.phase = Phase::Done;
            return Effects {
                shown_changed,
                next_wake: None,
            };
        }
        if coalesce {
            return self.step_coalesced(len, live, now);
        }
        if len > self.last_len {
            let added = (len - self.last_len) as f64;
            let gap = (now - self.last_arrival).clamp(0.016, 0.35);
            let inst_rate = (added / gap).clamp(24.0, 2400.0);
            let w = 1.0 - (-gap / 0.28).exp();
            self.arr_rate += (inst_rate - self.arr_rate) * w;
            self.ema_batch_dt = self.ema_batch_dt * 0.65 + gap * 0.35;
            self.last_arrival = now;
            self.last_len = len;
        }
        self.phase = if stalled && self.shown < len {
            Phase::Draining {
                started_at: now,
                from: self.shown,
            }
        } else {
            match (self.phase, live) {
                (Phase::Draining { started_at, from }, _) if self.shown < len => {
                    Phase::Draining { started_at, from }
                }
                (_, true) => Phase::Streaming,
                (Phase::Streaming | Phase::HoldingTable { .. }, false) if self.shown < len => {
                    Phase::Draining {
                        started_at: now,
                        from: self.shown,
                    }
                }
                _ => Phase::Done,
            }
        };
        let dt = if was_behind {
            (now - self.last_tick).clamp(0.0, MAX_STREAM_DT)
        } else {
            step_dt
        };
        self.last_tick = now;
        let target = match self.phase {
            Phase::Streaming | Phase::HoldingTable { .. } => {
                if self.cursor < len as f64 {
                    let (arr_rate, rate, cursor) = self.advance_streaming(len, now, dt);
                    self.arr_rate = arr_rate;
                    self.rate = rate;
                    self.cursor = cursor;
                }
                self.cursor.floor() as usize
            }
            Phase::Draining { started_at, from } => {
                if now >= started_at + DRAIN {
                    self.cursor = len as f64;
                    len
                } else {
                    let done = ((now - started_at) / DRAIN).clamp(0.0, 1.0);
                    let c = from as f64 + (len.saturating_sub(from) as f64) * done;
                    self.cursor = c.max(self.cursor).min(len as f64);
                    self.cursor.floor() as usize
                }
            }
            Phase::SupersededFlush { .. }
            | Phase::Inking { .. }
            | Phase::AwaitingEnd
            | Phase::Done => {
                self.cursor = len as f64;
                len
            }
        };
        let quiet_release = target >= len && now - self.last_arrival >= TABLE_HOLD_MAX_SECS;
        let draining = matches!(self.phase, Phase::Draining { .. });
        let snapped = if target >= len && (draining || matches!(self.phase, Phase::Done)) {
            self.phase = if live { Phase::Streaming } else { Phase::Done };
            len
        } else {
            snap_stream_slice_with(text, target, quiet_release || draining).max(self.shown.min(len))
        };
        if matches!(self.phase, Phase::Streaming)
            && target >= len
            && !quiet_release
            && snapped < snap_stream_slice_with(text, len, true)
        {
            self.phase = Phase::HoldingTable {
                release_at: self.last_arrival + TABLE_HOLD_MAX_SECS,
            };
        }
        let shown_changed = snapped != self.shown;
        self.shown = snapped;
        if self.shown >= len {
            self.phase = if live { Phase::Streaming } else { Phase::Done };
        }
        let next_wake = match self.phase {
            Phase::Streaming if self.cursor < len as f64 => {
                let next_k = next_reveal_offset(text, target, self.shown, quiet_release);
                Some(self.wake_dt_to_boundary(len, now, next_k, step_dt))
            }
            Phase::HoldingTable { release_at } => Some((release_at - now + WAKE_MARGIN).max(0.001)),
            Phase::Draining { started_at, from } if self.shown < len => {
                let rem = (started_at + DRAIN - now).max(0.0);
                let next_k = next_reveal_offset(text, target, self.shown, true);
                let dt_to_next = if next_k >= len || len <= from {
                    rem + WAKE_MARGIN
                } else {
                    let frac = (next_k.saturating_sub(from) as f64) / ((len - from) as f64);
                    (started_at + frac * DRAIN - now).max(0.0) + WAKE_MARGIN
                };
                Some(dt_to_next.max(step_dt).min(rem + WAKE_MARGIN))
            }
            _ => None,
        };
        Effects {
            shown_changed,
            next_wake,
        }
    }

    /// One leaky-bucket advance of `dt` seconds at `at`. Decay applies only to the post-quiet part
    /// of `dt`, so `cursor(dt)` is continuous and strictly increasing on `[0, MAX_STREAM_DT]`.
    fn advance_streaming(&self, len: usize, at: f64, dt: f64) -> (f64, f64, f64) {
        let quiet_threshold = self.ema_batch_dt * 1.25;
        let dt_post = ((at - self.last_arrival) - quiet_threshold).clamp(0.0, dt.max(0.0));
        let arr_rate = if dt_post > 0.0 {
            (self.arr_rate * (-dt_post / 0.45).exp()).max(24.0)
        } else {
            self.arr_rate
        };
        let backlog = len as f64 - self.cursor;
        let tau = (self.ema_batch_dt * 1.45).clamp(0.075, 0.260);
        let c_des = arr_rate * (self.ema_batch_dt * 0.65).clamp(0.025, 0.140);
        let v_target = if backlog >= c_des {
            arr_rate + (backlog - c_des) / tau
        } else {
            (arr_rate * (backlog / c_des.max(8.0)))
                .max(backlog / tau)
                .max(18.0)
        };
        let smooth_tau = if v_target > self.rate { 0.065 } else { 0.140 };
        let alpha = if dt > 0.0 {
            1.0 - (-dt / smooth_tau).exp()
        } else {
            0.0
        };
        let rate = self.rate + (v_target - self.rate) * alpha;
        let cursor = if dt > 0.0 {
            (self.cursor + rate * dt).min(len as f64)
        } else {
            self.cursor
        };
        (arr_rate, rate, cursor)
    }

    /// Earliest wake in `[step_dt, MAX_BOUNDARY_WAIT]` at which the cursor crosses `next_k`
    /// (10-step bisection), so no frame is drawn for a sub-word advance.
    fn wake_dt_to_boundary(&self, len: usize, now: f64, next_k: usize, step_dt: f64) -> f64 {
        let max_wait = MAX_BOUNDARY_WAIT.max(step_dt);
        let goal = next_k.min(len) as f64;
        let reaches = |dt: f64| self.advance_streaming(len, now + dt, dt).2 >= goal;
        let min_probe = (step_dt - WAKE_MARGIN).max(0.0);
        if reaches(min_probe) {
            return step_dt;
        }
        let max_probe = (max_wait - WAKE_MARGIN).max(min_probe);
        if !reaches(max_probe) {
            return max_wait;
        }
        let (mut lo, mut hi) = (min_probe, max_probe);
        for _ in 0..10 {
            let mid = 0.5 * (lo + hi);
            if reaches(mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        (hi + WAKE_MARGIN).clamp(step_dt, max_wait)
    }

    /// Software-renderer path: first chunk and final text immediately, mid-stream arrivals
    /// coalesced to latest content at <= 30 Hz, no drain tail.
    fn step_coalesced(&mut self, len: usize, live: bool, now: f64) -> Effects {
        if !live {
            let shown_changed = self.shown != len;
            self.snap_to_end(len, now);
            self.phase = Phase::Done;
            return Effects {
                shown_changed,
                next_wake: None,
            };
        }
        if len > self.last_len {
            self.last_arrival = now;
            self.last_len = len;
        }
        self.phase = Phase::Streaming;
        if self.shown >= len {
            self.cursor = len as f64;
            return Effects::default();
        }
        let next_due = self.last_tick + SOFTWARE_REVEAL_DT;
        if now < self.last_tick || now >= next_due {
            self.snap_to_end(len, now);
            return Effects {
                shown_changed: true,
                next_wake: None,
            };
        }
        Effects {
            shown_changed: false,
            next_wake: Some((next_due - now) + WAKE_MARGIN),
        }
    }

    fn snap_to_end(&mut self, len: usize, now: f64) {
        self.cursor = len as f64;
        self.shown = len;
        self.last_len = len;
        self.last_arrival = now;
        self.last_tick = now;
    }
}
