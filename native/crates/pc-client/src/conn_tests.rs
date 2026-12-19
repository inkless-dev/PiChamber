//! Connection state machine timings on a simulated clock.

use crate::conn::{Clock, ConnMachine, Effect, Failure, Input, Ms, State, Timings};
use crate::inbox::{LinkStatus, ResyncReason};

const WALL0: u64 = 1_800_000_000_000;

struct Sim {
    m: ConnMachine,
    /// Wall clock minus monotonic (changes when the machine "sleeps").
    skew: u64,
}

impl Sim {
    fn new(loopback: bool) -> Self {
        let mut m = ConnMachine::new(loopback, Timings::default());
        m.seed_jitter(42);
        Self { m, skew: WALL0 }
    }

    fn at(&mut self, t: Ms, input: Input) -> Vec<Effect> {
        self.m.step(
            Clock {
                mono: t,
                wall: t + self.skew,
            },
            input,
        )
    }

    fn current(&self) -> u64 {
        self.m.generation()
    }

    /// Run ticks at every deadline up to `until`, collecting effects.
    fn run_until(&mut self, until: Ms) -> Vec<(Ms, Effect)> {
        let mut out = Vec::new();
        while let Some(deadline) = self.m.next_deadline() {
            if deadline > until {
                break;
            }
            for e in self.at(deadline, Input::Tick) {
                out.push((deadline, e));
            }
        }
        out
    }

    fn fail(&mut self, t: Ms, failure: Failure) -> Vec<Effect> {
        let generation = self.current();
        self.at(
            t,
            Input::Failed {
                generation,
                failure,
            },
        )
    }

    fn open(&mut self, t: Ms) -> Vec<Effect> {
        let generation = self.current();
        self.at(t, Input::Opened { generation })
    }
}

fn connects(effects: &[(Ms, Effect)]) -> Vec<Ms> {
    effects
        .iter()
        .filter(|(_, e)| matches!(e, Effect::Connect { .. }))
        .map(|(t, _)| *t)
        .collect()
}

fn status(s: LinkStatus) -> Effect {
    Effect::Status(s)
}

#[test]
fn start_open_and_connect_timeout() {
    let mut sim = Sim::new(false);
    assert_eq!(
        sim.at(0, Input::Start),
        vec![
            status(LinkStatus::Connecting),
            Effect::Connect {
                generation: 1,
                reconnect: false
            }
        ]
    );
    assert_eq!(sim.m.next_deadline(), Some(2_000));
    // Nothing answers: abort at 2 s, retry 1 s later (remote).
    let effects = sim.run_until(3_000);
    assert!(effects.contains(&(2_000, Effect::Abort { generation: 1 })));
    assert!(effects.contains(&(2_000, status(LinkStatus::Disconnected))));
    assert_eq!(connects(&effects), vec![3_000]);
    assert_eq!(sim.open(3_100), vec![status(LinkStatus::Connected)]);
}

#[test]
fn loopback_retries_after_150ms() {
    let mut sim = Sim::new(true);
    sim.at(0, Input::Start);
    sim.open(10);
    sim.at(5_000, Input::Bytes { generation: 1 });
    sim.fail(5_000, Failure::Network);
    assert_eq!(sim.m.state(), &State::Backoff { until: 5_150 });
    let effects = sim.run_until(5_150);
    assert_eq!(
        effects,
        vec![(
            5_150,
            Effect::Connect {
                generation: 2,
                reconnect: true
            }
        )]
    );
}

#[test]
fn short_drops_are_never_shown() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.open(100);
    sim.at(5_000, Input::Bytes { generation: 1 });
    assert!(sim.fail(10_000, Failure::Network).is_empty());
    let effects = sim.run_until(11_000);
    assert_eq!(connects(&effects), vec![11_000]);
    assert_eq!(sim.open(11_200), vec![]);
    assert!(sim.run_until(20_000).is_empty());
    assert_eq!(sim.m.status(), &LinkStatus::Connected);
}

#[test]
fn disconnected_shows_after_two_seconds() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.open(100);
    sim.fail(10_000, Failure::Network);
    let effects = sim.run_until(12_000);
    // Retry at 11 s fails to open; the label appears at exactly 12 s.
    assert!(effects.contains(&(12_000, status(LinkStatus::Disconnected))));
    assert!(
        !effects
            .iter()
            .any(|(t, e)| *t < 12_000 && matches!(e, Effect::Status(_)))
    );
    let effects = sim.open(12_500);
    assert_eq!(effects, vec![status(LinkStatus::Connected)]);
}

#[test]
fn auth_failures_back_off_5_15_30_60() {
    let mut sim = Sim::new(true);
    sim.at(0, Input::Start);
    let mut t = 0;
    let mut waits = Vec::new();
    for _ in 0..5 {
        let effects = sim.fail(
            t,
            Failure::Status {
                status: 401,
                retry_after: None,
            },
        );
        if waits.is_empty() {
            assert!(effects.contains(&status(LinkStatus::AuthRequired)));
        }
        let State::AuthFailed { until } = *sim.m.state() else {
            panic!("{:?}", sim.m.state())
        };
        waits.push(until - t);
        t = until;
        assert_eq!(connects(&sim.run_until(until)), vec![until]);
    }
    assert_eq!(waits, vec![5_000, 15_000, 30_000, 60_000, 60_000]);
    // A good connection resets the auth ladder.
    sim.open(t + 10);
    sim.fail(
        t + 5_000,
        Failure::Status {
            status: 403,
            retry_after: None,
        },
    );
    assert_eq!(sim.m.state(), &State::AuthFailed { until: t + 10_000 });
}

#[test]
fn server_errors_back_off_exponentially_to_30s() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    let mut t = 0;
    let mut waits = Vec::new();
    for _ in 0..8 {
        sim.fail(
            t,
            Failure::Status {
                status: 502,
                retry_after: None,
            },
        );
        let State::Backoff { until } = *sim.m.state() else {
            panic!()
        };
        waits.push(until - t);
        t = until;
        sim.run_until(t);
    }
    let bases = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 30_000];
    for (wait, base) in waits.iter().zip(bases) {
        assert!(
            *wait >= base && *wait <= (base + base / 4).min(30_000),
            "{waits:?}"
        );
    }
    // Retry-After is honoured when longer.
    sim.fail(
        t,
        Failure::Status {
            status: 429,
            retry_after: Some(45.0),
        },
    );
    assert_eq!(sim.m.state(), &State::Backoff { until: t + 45_000 });
}

#[test]
fn loopback_503_is_short() {
    let mut sim = Sim::new(true);
    sim.at(0, Input::Start);
    let mut t = 0;
    let mut waits = Vec::new();
    for _ in 0..4 {
        sim.fail(
            t,
            Failure::Status {
                status: 503,
                retry_after: None,
            },
        );
        let State::Backoff { until } = *sim.m.state() else {
            panic!()
        };
        waits.push(until - t);
        t = until;
        sim.run_until(t);
    }
    assert_eq!(waits, vec![250, 500, 1_000, 1_000]);
}

#[test]
fn attempts_reset_only_after_a_healthy_second() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.fail(
        0,
        Failure::Status {
            status: 500,
            retry_after: None,
        },
    );
    sim.run_until(2_000);
    sim.fail(
        2_000,
        Failure::Status {
            status: 500,
            retry_after: None,
        },
    );
    let State::Backoff { until } = *sim.m.state() else {
        panic!()
    };
    assert!(until - 2_000 >= 2_000, "second failure doubles");
    sim.run_until(until);
    sim.open(until);
    // Dropped after 500 ms: not healthy, the ladder continues.
    sim.fail(
        until + 500,
        Failure::Status {
            status: 500,
            retry_after: None,
        },
    );
    let State::Backoff { until: next } = *sim.m.state() else {
        panic!()
    };
    assert!(next - (until + 500) >= 4_000);
    sim.run_until(next);
    sim.open(next);
    sim.fail(
        next + 1_500,
        Failure::Status {
            status: 500,
            retry_after: None,
        },
    );
    let State::Backoff { until: last } = *sim.m.state() else {
        panic!()
    };
    assert!(
        last - (next + 1_500) <= 1_250,
        "healthy connection reset the ladder"
    );
}

#[test]
fn silence_past_heartbeat_plus_grace_reconnects() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.open(0);
    sim.at(10_000, Input::Bytes { generation: 1 });
    assert_eq!(sim.m.next_deadline(), Some(30_000));
    assert!(sim.at(29_999, Input::Tick).is_empty());
    let effects = sim.at(30_000, Input::Tick);
    assert_eq!(effects, vec![Effect::Abort { generation: 1 }]);
    assert_eq!(connects(&sim.run_until(31_000)), vec![31_000]);
}

#[test]
fn wall_clock_jump_resyncs_instead_of_replaying() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.open(0);
    sim.at(4_000, Input::Bytes { generation: 1 });
    // NTP-sized drift is not a wake.
    sim.skew += 3_000;
    assert!(sim.at(5_000, Input::Tick).is_empty());
    // The machine slept for an hour: monotonic advanced 1 s, wall 1 h.
    sim.skew += 3_600_000;
    let effects = sim.at(6_000, Input::Tick);
    assert_eq!(
        effects,
        vec![
            Effect::Resync(ResyncReason::Wake),
            Effect::Abort { generation: 1 },
            Effect::Connect {
                generation: 2,
                reconnect: true
            },
        ]
    );
    // Not while idle or stopped.
    let mut idle = Sim::new(false);
    idle.at(0, Input::Tick);
    idle.skew += 3_600_000;
    assert!(idle.at(1_000, Input::Tick).is_empty());
}

#[test]
fn stale_reports_are_ignored_and_reconnect_now_skips_backoff() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    sim.fail(
        0,
        Failure::Status {
            status: 401,
            retry_after: None,
        },
    );
    let effects = sim.at(100, Input::ReconnectNow);
    assert_eq!(
        effects,
        vec![Effect::Connect {
            generation: 2,
            reconnect: false
        }]
    );
    // A late report from generation 1 changes nothing.
    assert!(
        sim.at(
            150,
            Input::Failed {
                generation: 1,
                failure: Failure::Network
            }
        )
        .is_empty()
    );
    assert!(sim.at(150, Input::Opened { generation: 1 }).is_empty());
    assert_eq!(sim.open(200), vec![status(LinkStatus::Connected)]);
    // While open, ReconnectNow does nothing.
    assert!(sim.at(300, Input::ReconnectNow).is_empty());
}

#[test]
fn rejected_cursor_asks_for_resync_and_stop_is_final() {
    let mut sim = Sim::new(false);
    sim.at(0, Input::Start);
    let effects = sim.fail(
        10,
        Failure::Status {
            status: 400,
            retry_after: None,
        },
    );
    assert!(effects.contains(&Effect::Resync(ResyncReason::CursorRejected)));
    assert_eq!(sim.m.state(), &State::Backoff { until: 1_010 });
    let effects = sim.fail(
        10,
        Failure::Status {
            status: 404,
            retry_after: None,
        },
    );
    assert!(effects.is_empty(), "no current generation in backoff");
    sim.run_until(1_010);
    let effects = sim.fail(
        1_020,
        Failure::Status {
            status: 404,
            retry_after: None,
        },
    );
    assert!(effects.contains(&status(LinkStatus::Refused { status: 404 })));
    let effects = sim.at(2_000, Input::Stop);
    assert_eq!(effects, vec![status(LinkStatus::Stopped)]);
    assert_eq!(sim.m.next_deadline(), None);
    assert!(sim.at(100_000, Input::Tick).is_empty());
}
