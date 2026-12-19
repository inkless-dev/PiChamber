//! The event-stream connection state machine. Pure: time comes in with
//! every input, timers are inputs ([`Input::Tick`]), and side effects come
//! out as [`Effect`]s. `stream.rs` drives it with real threads and clocks;
//! tests drive it with a simulated clock.
//!
//! Timings (`PLAN.md` §5a rules 9 and 10, OpenCode `client/worker.rs`):
//! see [`Timings`] and the README table.

use crate::inbox::{LinkStatus, ResyncReason};

/// Milliseconds on the monotonic clock (any origin).
pub type Ms = u64;

/// One clock sample: monotonic and wall-clock milliseconds taken together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub mono: Ms,
    /// Unix epoch milliseconds.
    pub wall: u64,
}

/// All tunable constants.
#[derive(Debug, Clone, PartialEq)]
pub struct Timings {
    /// Response headers must arrive within this.
    pub connect_timeout: Ms,
    /// Retry after an ordinary drop (remote).
    pub retry: Ms,
    /// Retry after an ordinary drop (loopback).
    pub retry_loopback: Ms,
    /// A connection must stay up this long before failures reset.
    pub healthy_after: Ms,
    /// 401/403 (and other permanent 4xx) delays; the last one repeats.
    pub auth_backoff: [Ms; 4],
    /// 408/429/5xx: `base << min(attempt-1, 5)`, capped.
    pub server_backoff_base: Ms,
    pub server_backoff_cap: Ms,
    /// Loopback 503 (daemon draining or starting): `250 << min(attempt-1, 2)`.
    pub loopback_503_base: Ms,
    /// No bytes for longer than heartbeat + grace means the socket is dead.
    pub heartbeat: Ms,
    pub stale_grace: Ms,
    /// A drop shorter than this is never shown to the user.
    pub quiet: Ms,
    /// Wall clock ahead of monotonic by more than this means we slept.
    pub wall_jump: Ms,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            connect_timeout: 2_000,
            retry: 1_000,
            retry_loopback: 150,
            healthy_after: 1_000,
            auth_backoff: [5_000, 15_000, 30_000, 60_000],
            server_backoff_base: 1_000,
            server_backoff_cap: 30_000,
            loopback_503_base: 250,
            heartbeat: 15_000,
            stale_grace: 5_000,
            quiet: 2_000,
            wall_jump: 5_000,
        }
    }
}

/// Why a connection attempt or an open stream ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Refused, reset, DNS, TLS, or EOF.
    Network,
    /// Non-200 answer to the stream request. `retry_after` in seconds.
    Status {
        status: u16,
        retry_after: Option<f64>,
    },
}

/// Machine input. `generation` ties reader reports to their attempt;
/// reports from an older generation are ignored.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Start,
    /// Response headers (200) arrived.
    Opened {
        generation: u64,
    },
    /// Bytes (events or heartbeats) arrived at the given monotonic time.
    Bytes {
        generation: u64,
    },
    Failed {
        generation: u64,
        failure: Failure,
    },
    /// A timer may have expired.
    Tick,
    /// Deliberate reconnect now (sign-in, network change, token change):
    /// interrupts any backoff.
    ReconnectNow,
    Stop,
}

/// What the driver must do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Open a stream with this generation, resuming from the caller's cursor.
    Connect { generation: u64, reconnect: bool },
    /// Abandon the stream of this generation.
    Abort { generation: u64 },
    /// The UI-visible link status changed.
    Status(LinkStatus),
    /// Discard the backlog and tell the sync layer to resync.
    Resync(ResyncReason),
}

/// The machine's state.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Idle,
    Connecting {
        generation: u64,
        deadline: Ms,
    },
    Open {
        generation: u64,
        since: Ms,
        last_bytes: Ms,
    },
    /// Waiting to retry after a failure.
    Backoff {
        until: Ms,
    },
    /// Waiting after 401/403 or another permanent refusal.
    AuthFailed {
        until: Ms,
    },
    Closed,
}

/// The connection machine for one server's event stream.
#[derive(Debug, Clone)]
pub struct ConnMachine {
    pub timings: Timings,
    loopback: bool,
    state: State,
    generation: u64,
    /// Consecutive failures since the last healthy connection.
    attempt: u32,
    auth_attempt: u32,
    ever_opened: bool,
    /// When the current outage began (for the 2 s quiet window).
    down_since: Option<Ms>,
    shown: LinkStatus,
    last_clock: Option<Clock>,
    jitter_seed: u64,
}

impl ConnMachine {
    pub fn new(loopback: bool, timings: Timings) -> Self {
        Self {
            timings,
            loopback,
            state: State::Idle,
            generation: 0,
            attempt: 0,
            auth_attempt: 0,
            ever_opened: false,
            down_since: None,
            shown: LinkStatus::Connecting,
            last_clock: None,
            jitter_seed: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn status(&self) -> &LinkStatus {
        &self.shown
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The earliest time a [`Input::Tick`] has something to do.
    pub fn next_deadline(&self) -> Option<Ms> {
        let state_deadline = match &self.state {
            State::Connecting { deadline, .. } => Some(*deadline),
            State::Open { last_bytes, .. } => Some(last_bytes + self.stale_after()),
            State::Backoff { until } | State::AuthFailed { until } => Some(*until),
            State::Idle | State::Closed => None,
        };
        let quiet = match self.down_since {
            Some(since) if self.quiet_pending() => Some(since + self.timings.quiet),
            _ => None,
        };
        match (state_deadline, quiet) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// A drop is being hidden behind the quiet window.
    fn quiet_pending(&self) -> bool {
        matches!(self.shown, LinkStatus::Connected | LinkStatus::Connecting)
    }

    fn stale_after(&self) -> Ms {
        self.timings.heartbeat + self.timings.stale_grace
    }

    /// Advance the machine.
    pub fn step(&mut self, now: Clock, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        let slept = self.detect_wake(now);
        if slept && !matches!(self.state, State::Idle | State::Closed) {
            effects.push(Effect::Resync(ResyncReason::Wake));
            self.abort_current(&mut effects);
            // The old socket is presumed dead; reconnect at once.
            self.attempt = 0;
            self.mark_down(now.mono);
            self.connect(now.mono, &mut effects);
        }
        let t = now.mono;
        match input {
            Input::Start => {
                if matches!(self.state, State::Idle | State::Closed) {
                    self.shown = LinkStatus::Connecting;
                    effects.push(Effect::Status(LinkStatus::Connecting));
                    // The first connect also gets the quiet window.
                    self.down_since = Some(t);
                    self.connect(t, &mut effects);
                }
            }
            Input::Stop => {
                self.abort_current(&mut effects);
                self.state = State::Closed;
                self.set_status(LinkStatus::Stopped, &mut effects);
            }
            Input::ReconnectNow => {
                if !matches!(self.state, State::Idle | State::Closed | State::Open { .. }) {
                    self.abort_current(&mut effects);
                    self.connect(t, &mut effects);
                }
            }
            Input::Opened { generation } => {
                if let State::Connecting { generation: g, .. } = self.state
                    && g == generation
                {
                    self.state = State::Open {
                        generation,
                        since: t,
                        last_bytes: t,
                    };
                    self.ever_opened = true;
                    self.auth_attempt = 0;
                    self.down_since = None;
                    self.set_status(LinkStatus::Connected, &mut effects);
                }
            }
            Input::Bytes { generation } => {
                if let State::Open {
                    generation: g,
                    last_bytes,
                    since,
                } = &mut self.state
                    && *g == generation
                {
                    *last_bytes = t;
                    if t.saturating_sub(*since) >= self.timings.healthy_after {
                        self.attempt = 0;
                    }
                }
            }
            Input::Failed {
                generation,
                failure,
            } => {
                if self.current_generation() == Some(generation) {
                    self.fail(t, failure, &mut effects);
                }
            }
            Input::Tick => self.tick(t, &mut effects),
        }
        effects
    }

    fn current_generation(&self) -> Option<u64> {
        match self.state {
            State::Connecting { generation, .. } | State::Open { generation, .. } => {
                Some(generation)
            }
            _ => None,
        }
    }

    fn detect_wake(&mut self, now: Clock) -> bool {
        let previous = self.last_clock.replace(now);
        let Some(previous) = previous else {
            return false;
        };
        let mono = now.mono.saturating_sub(previous.mono);
        let wall = now.wall.saturating_sub(previous.wall);
        wall > mono + self.timings.wall_jump
    }

    fn tick(&mut self, t: Ms, effects: &mut Vec<Effect>) {
        if let Some(since) = self.down_since
            && self.quiet_pending()
            && t >= since + self.timings.quiet
        {
            self.set_status(LinkStatus::Disconnected, effects);
        }
        match self.state.clone() {
            State::Connecting {
                generation,
                deadline,
            } if t >= deadline => {
                effects.push(Effect::Abort { generation });
                self.fail(t, Failure::Network, effects);
            }
            State::Open {
                generation,
                last_bytes,
                ..
            } if t >= last_bytes + self.stale_after() => {
                effects.push(Effect::Abort { generation });
                self.fail(t, Failure::Network, effects);
            }
            State::Backoff { until } | State::AuthFailed { until } if t >= until => {
                self.connect(t, effects);
            }
            _ => {}
        }
    }

    fn abort_current(&mut self, effects: &mut Vec<Effect>) {
        if let Some(generation) = self.current_generation() {
            effects.push(Effect::Abort { generation });
        }
    }

    fn connect(&mut self, t: Ms, effects: &mut Vec<Effect>) {
        self.generation += 1;
        self.state = State::Connecting {
            generation: self.generation,
            deadline: t + self.timings.connect_timeout,
        };
        effects.push(Effect::Connect {
            generation: self.generation,
            reconnect: self.ever_opened,
        });
    }

    fn mark_down(&mut self, t: Ms) {
        if self.down_since.is_none() {
            self.down_since = Some(t);
        }
    }

    fn set_status(&mut self, status: LinkStatus, effects: &mut Vec<Effect>) {
        if self.shown != status {
            self.shown = status.clone();
            effects.push(Effect::Status(status));
        }
    }

    fn fail(&mut self, t: Ms, failure: Failure, effects: &mut Vec<Effect>) {
        if let State::Open { since, .. } = self.state
            && t.saturating_sub(since) >= self.timings.healthy_after
        {
            self.attempt = 0;
        }
        self.attempt = self.attempt.saturating_add(1);
        self.mark_down(t);
        let delay = match failure {
            Failure::Status {
                status: 401 | 403, ..
            } => {
                return self.auth_wait(t, LinkStatus::AuthRequired, effects);
            }
            Failure::Status { status: 400, .. } => {
                // The server refused our query (normally the resume cursor).
                effects.push(Effect::Resync(ResyncReason::CursorRejected));
                self.plain_delay()
            }
            Failure::Status {
                status,
                retry_after,
            } if status == 408 || status == 429 || status >= 500 => {
                let base = self.server_delay(status);
                let honoured = retry_after
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .map(|s| ((s * 1000.0) as Ms).min(5 * 60_000))
                    .unwrap_or(0);
                base.max(honoured)
            }
            Failure::Status { status, .. } => {
                return self.auth_wait(t, LinkStatus::Refused { status }, effects);
            }
            Failure::Network => self.plain_delay(),
        };
        self.state = State::Backoff { until: t + delay };
        if let Some(since) = self.down_since
            && t >= since + self.timings.quiet
        {
            self.set_status(LinkStatus::Disconnected, effects);
        }
    }

    fn auth_wait(&mut self, t: Ms, status: LinkStatus, effects: &mut Vec<Effect>) {
        let index = (self.auth_attempt as usize).min(self.timings.auth_backoff.len() - 1);
        self.auth_attempt = self.auth_attempt.saturating_add(1);
        self.state = State::AuthFailed {
            until: t + self.timings.auth_backoff[index],
        };
        self.set_status(status, effects);
    }

    fn plain_delay(&self) -> Ms {
        if self.loopback {
            self.timings.retry_loopback
        } else {
            self.timings.retry
        }
    }

    fn server_delay(&mut self, status: u16) -> Ms {
        let shift = self.attempt.saturating_sub(1);
        if self.loopback && status == 503 {
            return (self.timings.loopback_503_base << shift.min(2)).min(self.timings.retry);
        }
        let base =
            (self.timings.server_backoff_base << shift.min(5)).min(self.timings.server_backoff_cap);
        (base + self.jitter(base / 4)).min(self.timings.server_backoff_cap)
    }

    /// Deterministic xorshift jitter in `0..=max`.
    fn jitter(&mut self, max: Ms) -> Ms {
        let mut x = self.jitter_seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.jitter_seed = x;
        if max == 0 { 0 } else { x % (max + 1) }
    }

    /// Seed the jitter (tests; the driver seeds from the clock).
    pub fn seed_jitter(&mut self, seed: u64) {
        self.jitter_seed = seed | 1;
    }
}
