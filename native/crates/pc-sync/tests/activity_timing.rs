//! Turn timing driven through the store (`session-activity-timing.ts` call sites).

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use pc_sync::Store;
use serde_json::json;

/// A store on a clock the test advances.
fn timed(start: f64) -> (Store, Arc<Mutex<f64>>) {
    let clock = Arc::new(Mutex::new(start));
    let c = clock.clone();
    let mut s = Store::with_clock(move || *c.lock().unwrap());
    s.establish_epoch(EPOCH);
    (s, clock)
}

fn set(clock: &Arc<Mutex<f64>>, v: f64) {
    *clock.lock().unwrap() = v;
}

#[test]
fn adopts_the_server_start_with_the_clock_offset() {
    let (mut s, _) = timed(2_000_000.0);
    // Server clock is 500s ahead of this client; the turn began 42s before its "now".
    apply(
        &mut s,
        &[ev(
            "session.lifecycle",
            1,
            json!({"state": "busy", "runStartedAt": 2_500_000.0 - 42_000.0, "serverNow": 2_500_000.0}),
        )],
    );
    assert_eq!(s.activity_started_at(SID), Some(2_000_000.0 - 42_000.0));
}

#[test]
fn a_busy_event_without_a_start_does_not_reset_an_existing_one() {
    let (mut s, clock) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev(
            "session.lifecycle",
            1,
            json!({"state": "busy", "runStartedAt": 1_970_000.0, "serverNow": 2_000_000.0}),
        )],
    );
    set(&clock, 2_010_000.0);
    apply(
        &mut s,
        &[
            ev("session.lifecycle", 2, json!({"state": "busy"})),
            ev(
                "session.lifecycle",
                3,
                json!({"state": "retry", "attempt": 1}),
            ),
        ],
    );
    assert_eq!(s.activity_started_at(SID), Some(1_970_000.0));
}

#[test]
fn a_local_start_is_measured_when_the_server_gives_none() {
    let (mut s, _) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    assert_eq!(s.activity_started_at(SID), Some(2_000_000.0));
}

#[test]
fn idle_settles_with_the_turn_duration() {
    let (mut s, clock) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    set(&clock, 2_065_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 2, json!({"state": "idle"}))],
    );
    assert_eq!(s.activity_started_at(SID), None);
    assert_eq!(s.activity_settled_ms(SID), Some(65_000.0));
    assert_eq!(s.export_persisted(), None);
    // The next turn clears the settled duration.
    apply(
        &mut s,
        &[ev("session.lifecycle", 3, json!({"state": "busy"}))],
    );
    assert_eq!(s.activity_settled_ms(SID), None);
}

#[test]
fn an_error_event_settles_the_turn() {
    let (mut s, clock) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    set(&clock, 2_003_000.0);
    apply(
        &mut s,
        &[ev(
            "session.error",
            2,
            json!({"code": "X", "message": "boom"}),
        )],
    );
    assert_eq!(s.activity_settled_ms(SID), Some(3_000.0));
}

#[test]
fn a_snapshot_event_and_a_detail_adopt_the_server_start() {
    let (mut s, _) = timed(2_000_000.0);
    let d = detail(
        0,
        json!([]),
        json!({"lifecycle": "busy", "isStreaming": true, "runStartedAt": 1_990_000.0, "serverNow": 2_000_000.0}),
    );
    s.apply_detail(&d).unwrap();
    assert_eq!(s.activity_started_at(SID), Some(1_990_000.0));

    // Reconnect: a later detail with an earlier origin moves the count back, never forward.
    let later = detail(
        0,
        json!([]),
        json!({"lifecycle": "busy", "isStreaming": true, "runStartedAt": 1_999_000.0, "serverNow": 2_000_000.0}),
    );
    s.apply_detail(&later).unwrap();
    assert_eq!(s.activity_started_at(SID), Some(1_990_000.0));
}

#[test]
fn a_busy_detail_without_a_start_begins_counting_from_now() {
    let (mut s, _) = timed(2_000_000.0);
    let d = detail(
        0,
        json!([]),
        json!({"lifecycle": "busy", "isStreaming": true}),
    );
    s.apply_detail(&d).unwrap();
    assert_eq!(s.activity_started_at(SID), Some(2_000_000.0));
}

#[test]
fn persisted_start_is_resumed_after_restart() {
    let (mut first, clock) = timed(2_000_000.0);
    apply(
        &mut first,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    set(&clock, 2_020_000.0);
    let saved = first.export_persisted().expect("payload");

    // A new process 5s later; the first live busy event resumes the old start.
    let (mut second, _) = timed(2_025_000.0);
    second.restore_persisted(&saved);
    apply(
        &mut second,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    assert_eq!(second.activity_started_at(SID), Some(2_000_000.0));
}

#[test]
fn deletion_and_a_forced_idle_drop_the_timing() {
    let (mut s, _) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    s.commit_deletion(SID);
    assert_eq!(s.activity_started_at(SID), None);
    assert_eq!(s.export_persisted(), None);

    let (mut s, _) = timed(2_000_000.0);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    s.on_epoch_changed("epoch-2");
    assert_eq!(s.activity_started_at(SID), None);
}
