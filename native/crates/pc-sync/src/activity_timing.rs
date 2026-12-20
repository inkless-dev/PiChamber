//! Per-session turn timing behind the sidebar activity readout. Port of
//! `sync/session-activity-timing.ts` (and `toClientTimestamp`).
//!
//! The lifecycle status is a bare `busy | retry | idle` union, so a status
//! update alone cannot establish a turn boundary. A server `runStartedAt`
//! (plus `serverNow`, to cancel clock skew) is adopted when present; otherwise
//! the turn is measured from the first active observation. A repeated busy
//! event means "still running", never "just started".
//!
//! Two maps with different lifetimes:
//! - `started` (sessions observed active now) is persisted so a restart
//!   resumes the same count;
//! - `settled` (duration of the turn that just finished) is memory only.
//!
//! A persisted record is a lookup table, never a claim of activity. Only the
//! live `idle`/`error` events retire it (they fire once), plus two bounds:
//! a liveness stamp compared against the app's load time ([`MAX_AWAY_MS`]) and
//! an adoption window after load ([`RESTORE_ADOPTION_WINDOW_MS`]).
//!
//! Everything here is pure: callers pass `now` explicitly.

use std::collections::{HashMap, VecDeque};

use serde_json::{Map, Value, json};

use crate::model::{Ms, to_client_timestamp};

/// Finished turns remembered at once.
pub const SETTLED_LIMIT: usize = 200;
/// A turn running longer than this is a stale record, not a turn.
pub const MAX_TURN_AGE_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// How long the app may have been gone (liveness stamp to load time) and
/// still resume its counters.
pub const MAX_AWAY_MS: f64 = 30_000.0;
/// Refresh the persisted liveness stamp at most this often during a turn.
pub const LIVENESS_PERSIST_INTERVAL_MS: f64 = 15_000.0;
/// How long after load a persisted record may still be adopted.
pub const RESTORE_ADOPTION_WINDOW_MS: f64 = 90_000.0;
/// A server start this far ahead of the client clock is rejected.
const MAX_FUTURE_SKEW_MS: f64 = 60_000.0;

/// Persisted per session: when the turn began and when it was last alive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PersistedStart {
    pub start: Ms,
    pub seen: Ms,
}

/// The timing state. Owned by the [`Store`](crate::Store).
#[derive(Debug, Clone, Default)]
pub struct ActivityTiming {
    started: HashMap<String, Ms>,
    settled: HashMap<String, Ms>,
    settled_order: VecDeque<String>,
    /// Last moment each live start was observed active.
    live_seen: HashMap<String, Ms>,
    restored: HashMap<String, PersistedStart>,
    /// When this app run began; the reference for "how long gone".
    loaded_at: Ms,
    last_persist_at: Ms,
    persist_due: bool,
}

impl ActivityTiming {
    pub fn new(loaded_at: Ms) -> Self {
        Self {
            loaded_at,
            ..Self::default()
        }
    }

    /// Treat what follows as a fresh app load (runtime switch, tests).
    pub fn reset(&mut self, loaded_at: Ms) {
        *self = Self::new(loaded_at);
    }

    // ------------------------------------------------------------- reads

    /// Client-epoch ms a running turn began, if one is tracked.
    pub fn started_at(&self, id: &str) -> Option<Ms> {
        self.started.get(id).copied()
    }

    /// How long the last finished turn took, if it was watched from its start.
    pub fn settled_ms(&self, id: &str) -> Option<Ms> {
        self.settled.get(id).copied()
    }

    // ------------------------------------------------------- persistence

    fn is_resumable(&self, entry: &PersistedStart, now: Ms) -> bool {
        entry.start <= now
            && now - entry.start <= MAX_TURN_AGE_MS
            && entry.seen <= now
            // Negative when this run wrote the stamp itself: trivially fresh.
            && self.loaded_at - entry.seen <= MAX_AWAY_MS
    }

    /// Load a previously exported payload. Malformed payloads and entries
    /// that are stale, quiet or future-dated are ignored. Replaces any
    /// earlier restore; live starts are untouched.
    pub fn restore(&mut self, raw: &str, now: Ms) {
        self.restored.clear();
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        for (id, value) in map {
            let Some(entry) = parse_entry(&value) else {
                continue;
            };
            if self.is_resumable(&entry, now) {
                self.restored.insert(id, entry);
            }
        }
    }

    /// The payload to save: live starts merged over restored-but-unconfirmed
    /// ones (quiet restored entries drop out here). `None` means nothing is
    /// worth keeping and the saved copy should be removed. Call on change
    /// ([`Self::take_persist_due`]) and as the app goes to the background.
    /// Stamps every live start as alive at `now`.
    pub fn export(&mut self, now: Ms) -> Option<String> {
        for id in self.started.keys() {
            self.live_seen.insert(id.clone(), now);
        }
        self.write(now)
    }

    fn write(&mut self, now: Ms) -> Option<String> {
        self.last_persist_at = now;
        self.persist_due = false;
        let mut payload = Map::new();
        for (id, entry) in &self.restored {
            if self.is_resumable(entry, now) {
                payload.insert(id.clone(), entry_json(entry));
            }
        }
        for (id, &start) in &self.started {
            let seen = self.live_seen.get(id).copied().unwrap_or(now);
            payload.insert(id.clone(), entry_json(&PersistedStart { start, seen }));
        }
        if payload.is_empty() {
            None
        } else {
            Some(Value::Object(payload).to_string())
        }
    }

    /// True once if the persisted copy changed (or a long turn's liveness
    /// stamp is due a refresh) since the last export.
    pub fn take_persist_due(&mut self) -> bool {
        std::mem::take(&mut self.persist_due)
    }

    fn adoptable(&mut self, now: Ms) -> &HashMap<String, PersistedStart> {
        if now - self.loaded_at > RESTORE_ADOPTION_WINDOW_MS {
            self.restored.clear();
        }
        &self.restored
    }

    // -------------------------------------------------------- transitions

    /// `observeSessionActivityTiming(id, 'active')`. Busy repeats throughout
    /// a turn, so an existing start is kept; a new one prefers a surviving
    /// persisted start over `now`.
    pub fn observe_active(&mut self, id: &str, now: Ms) {
        let restored_start = self.adoptable(now).get(id).map(|e| e.start);
        self.live_seen.insert(id.to_owned(), now);
        if !self.started.contains_key(id) {
            self.started
                .insert(id.to_owned(), restored_start.unwrap_or(now));
            self.settled.remove(id);
            self.settled_order.retain(|s| s != id);
            self.persist_due = true;
        } else if now - self.last_persist_at >= LIVENESS_PERSIST_INTERVAL_MS {
            self.persist_due = true;
        }
    }

    /// `observeSessionActivityTiming(id, 'settled')`: a live, one-shot end of
    /// turn. Retires the persisted record; a turn watched from its start
    /// yields a duration.
    pub fn observe_settled(&mut self, id: &str, now: Ms) {
        if self.restored.remove(id).is_some() {
            self.persist_due = true;
        }
        if let Some(start) = self.started.remove(id) {
            self.live_seen.remove(id);
            self.set_settled(id, (now - start).max(0.0));
            self.persist_due = true;
        }
    }

    fn set_settled(&mut self, id: &str, ms: Ms) {
        if self.settled.insert(id.to_owned(), ms).is_some() {
            self.settled_order.retain(|s| s != id);
        }
        self.settled_order.push_back(id.to_owned());
        while self.settled.len() > SETTLED_LIMIT {
            let Some(oldest) = self.settled_order.pop_front() else {
                break;
            };
            self.settled.remove(&oldest);
        }
    }

    /// `adoptServerRunTiming`: the server's authoritative start for an active
    /// turn, shifted onto the client clock. Only moves an existing start
    /// earlier, never later. Rejects starts older than a day or implausibly
    /// in the future.
    pub fn adopt_server(&mut self, id: &str, run_started_at: Ms, server_now: Option<Ms>, now: Ms) {
        if !run_started_at.is_finite() {
            return;
        }
        let Some(client_start) = to_client_timestamp(Some(run_started_at), server_now, now) else {
            return;
        };
        if now - client_start > MAX_TURN_AGE_MS || client_start > now + MAX_FUTURE_SKEW_MS {
            return;
        }
        if self.started.get(id).is_some_and(|&e| client_start >= e) {
            return;
        }
        self.started.insert(id.to_owned(), client_start);
        self.settled.remove(id);
        self.settled_order.retain(|s| s != id);
        self.live_seen.insert(id.to_owned(), now);
        self.persist_due = true;
    }

    /// `removeSessionActivityTiming`: deletion, or a row forced idle without a
    /// live end-of-turn event.
    pub fn remove(&mut self, id: &str) {
        let restored = self.restored.remove(id).is_some();
        let started = self.started.remove(id).is_some();
        let settled = self.settled.remove(id).is_some();
        self.settled_order.retain(|s| s != id);
        self.live_seen.remove(id);
        if started || restored {
            self.persist_due = true;
        }
        let _ = settled;
    }
}

fn entry_json(entry: &PersistedStart) -> Value {
    json!({"start": entry.start, "seen": entry.seen})
}

fn parse_entry(value: &Value) -> Option<PersistedStart> {
    let object = value.as_object()?;
    let start = object.get("start")?.as_f64().filter(|v| v.is_finite())?;
    let seen = object.get("seen")?.as_f64().filter(|v| v.is_finite())?;
    Some(PersistedStart { start, seen })
}

/// `formatSessionActivityDuration`: compact turn duration for a session row:
/// `7s`, `1m 23s`, `1h 2m`. Seconds are dropped past an hour.
pub fn format_session_activity_duration(duration_ms: Ms) -> String {
    const SECOND: f64 = 1000.0;
    const MINUTE: f64 = 60.0 * SECOND;
    const HOUR: f64 = 60.0 * MINUTE;
    let total = if duration_ms.is_nan() {
        0.0
    } else {
        duration_ms.max(0.0)
    };
    if total < MINUTE {
        format!("{}s", (total / SECOND).floor())
    } else if total < HOUR {
        format!(
            "{}m {}s",
            (total / MINUTE).floor(),
            ((total % MINUTE) / SECOND).floor()
        )
    } else {
        format!(
            "{}h {}m",
            (total / HOUR).floor(),
            ((total % HOUR) / MINUTE).floor()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Ms = 1_000_000_000.0;

    fn timing() -> ActivityTiming {
        ActivityTiming::new(NOW)
    }

    /// A previous run's saved payload; `loaded_ago` places this run's load in the past.
    fn reload(payload: Value, loaded_ago: Ms) -> ActivityTiming {
        let mut t = ActivityTiming::new(NOW - loaded_ago);
        t.restore(&payload.to_string(), NOW);
        t
    }

    fn running_until_reload(age: Ms, loaded_ago: Ms, quiet_for: Ms) -> (Ms, Value) {
        let start = NOW - age;
        (
            start,
            json!({"ses_a": {"start": start, "seen": NOW - loaded_ago - quiet_for}}),
        )
    }

    #[test]
    fn starts_on_first_active_and_stays_stable() {
        let mut t = timing();
        t.observe_active("a", NOW);
        t.observe_active("a", NOW + 5_000.0);
        assert_eq!(t.started_at("a"), Some(NOW));
    }

    #[test]
    fn settling_converts_start_into_duration() {
        let mut t = timing();
        t.observe_active("a", NOW);
        t.observe_settled("a", NOW + 7_400.0);
        assert_eq!(t.started_at("a"), None);
        assert_eq!(t.settled_ms("a"), Some(7_400.0));
    }

    #[test]
    fn new_turn_clears_previous_settled_duration() {
        let mut t = timing();
        t.observe_active("a", NOW);
        t.observe_settled("a", NOW + 1.0);
        t.observe_active("a", NOW + 2.0);
        assert_eq!(t.settled_ms("a"), None);
        assert!(t.started_at("a").is_some());
    }

    #[test]
    fn settling_a_never_active_session_yields_nothing() {
        let mut t = timing();
        t.observe_settled("a", NOW);
        assert_eq!((t.started_at("a"), t.settled_ms("a")), (None, None));
    }

    #[test]
    fn unrelated_settle_leaves_a_running_turn_alone() {
        let mut t = timing();
        t.observe_active("other", NOW);
        t.observe_active("a", NOW + 1.0);
        t.observe_settled("other", NOW + 2.0);
        assert_eq!(t.started_at("other"), None);
        assert_eq!(t.started_at("a"), Some(NOW + 1.0));
    }

    #[test]
    fn persists_start_and_liveness_stamp() {
        let mut t = timing();
        t.observe_active("a", NOW);
        let payload: Value = serde_json::from_str(&t.export(NOW + 3_000.0).unwrap()).unwrap();
        assert_eq!(payload["a"]["start"], json!(NOW));
        assert_eq!(payload["a"]["seen"], json!(NOW + 3_000.0));
    }

    #[test]
    fn clears_persisted_record_when_turn_ends() {
        let mut t = timing();
        t.observe_active("a", NOW);
        t.observe_settled("a", NOW + 1.0);
        assert_eq!(t.export(NOW + 2.0), None);
    }

    #[test]
    fn resumes_persisted_start_when_live_event_reports_active() {
        let (start, payload) = running_until_reload(90_000.0, 0.0, 1_000.0);
        let mut t = reload(payload, 0.0);
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(start));
    }

    #[test]
    fn turn_after_a_resumed_one_counts_from_zero() {
        let (start, payload) = running_until_reload(90_000.0, 0.0, 1_000.0);
        let mut t = reload(payload, 0.0);
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(start));
        t.observe_settled("ses_a", NOW + 1.0);
        t.observe_active("ses_a", NOW + 2.0);
        assert_eq!(t.started_at("ses_a"), Some(NOW + 2.0));
    }

    #[test]
    fn live_idle_retires_persisted_record() {
        let (_, payload) = running_until_reload(90_000.0, 0.0, 1_000.0);
        let mut t = reload(payload, 0.0);
        t.observe_settled("ses_a", NOW);
        t.observe_active("ses_a", NOW + 1.0);
        assert_eq!(t.started_at("ses_a"), Some(NOW + 1.0));
    }

    #[test]
    fn resumes_even_when_bootstrap_takes_most_of_a_minute() {
        let (start, payload) = running_until_reload(300_000.0, 45_000.0, 1_000.0);
        let mut t = reload(payload, 45_000.0);
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(start));
    }

    #[test]
    fn does_not_adopt_after_the_adoption_window() {
        let (_, payload) = running_until_reload(300_000.0, 300_000.0, 1_000.0);
        let mut t = reload(payload, 300_000.0);
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(NOW));
    }

    #[test]
    fn does_not_resume_a_quiet_liveness_stamp() {
        let mut t = reload(
            json!({"ses_a": {"start": NOW - 300_000.0, "seen": NOW - 240_000.0}}),
            0.0,
        );
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(NOW));
    }

    #[test]
    fn does_not_resume_a_turn_older_than_max_age() {
        let mut t = reload(
            json!({"ses_a": {"start": NOW - 48.0 * 3_600_000.0, "seen": NOW - 1_000.0}}),
            0.0,
        );
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(NOW));
    }

    #[test]
    fn ignores_malformed_payloads() {
        let mut t = timing();
        t.restore("not json", NOW);
        t.observe_active("ses_a", NOW);
        assert_eq!(t.started_at("ses_a"), Some(NOW));
    }

    #[test]
    fn ignores_wrong_shape_or_future_entries() {
        let mut t = reload(
            json!({
                "ses_a": NOW - 5_000.0,
                "ses_b": {"start": "nope", "seen": NOW},
                "ses_c": {"start": NOW + 60_000.0, "seen": NOW},
                "ses_d": {"start": NOW - 5_000.0, "seen": NOW + 60_000.0},
            }),
            0.0,
        );
        for id in ["ses_a", "ses_b", "ses_c", "ses_d"] {
            t.observe_active(id, NOW);
            assert_eq!(t.started_at(id), Some(NOW), "{id}");
        }
    }

    #[test]
    fn quiet_record_ages_out_on_next_export() {
        let mut t = reload(
            json!({"ses_quiet": {"start": NOW - 300_000.0, "seen": NOW - 240_000.0}}),
            0.0,
        );
        t.observe_active("ses_a", NOW);
        let payload: Value = serde_json::from_str(&t.export(NOW).unwrap()).unwrap();
        assert!(payload.get("ses_quiet").is_none());
        assert!(payload.get("ses_a").is_some());
    }

    #[test]
    fn unconfirmed_restored_record_survives_export() {
        let (_, payload) = running_until_reload(10_000.0, 0.0, 1_000.0);
        let mut t = reload(payload, 0.0);
        let out: Value = serde_json::from_str(&t.export(NOW).unwrap()).unwrap();
        assert!(out.get("ses_a").is_some());
    }

    #[test]
    fn removal_clears_live_settled_and_persisted() {
        let mut t = timing();
        t.observe_active("a", NOW);
        t.observe_active("b", NOW);
        t.observe_settled("b", NOW + 1.0);
        t.remove("a");
        t.remove("b");
        assert_eq!(t.started_at("a"), None);
        assert_eq!(t.settled_ms("b"), None);
        assert_eq!(t.export(NOW + 2.0), None);
    }

    #[test]
    fn server_start_gives_same_elapsed_across_skewed_clocks() {
        let server_now = 5_000_000.0;
        let started = server_now - 42_000.0;
        let mut a = timing();
        a.adopt_server("s", started, Some(server_now), NOW);
        let mut b = timing();
        let skewed = NOW + 5_000.0;
        b.adopt_server("s", started, Some(server_now), skewed);
        let elapsed_a = NOW - a.started_at("s").unwrap();
        let elapsed_b = skewed - b.started_at("s").unwrap();
        assert_eq!(elapsed_a, 42_000.0);
        assert_eq!(elapsed_b, 42_000.0);
    }

    #[test]
    fn adopt_never_moves_a_start_forward() {
        let mut t = timing();
        t.adopt_server("s", NOW - 30_000.0, Some(NOW), NOW);
        t.adopt_server("s", NOW - 100.0, Some(NOW), NOW);
        assert_eq!(t.started_at("s"), Some(NOW - 30_000.0));
        // An earlier server start does move it back.
        t.adopt_server("s", NOW - 40_000.0, Some(NOW), NOW);
        assert_eq!(t.started_at("s"), Some(NOW - 40_000.0));
    }

    #[test]
    fn adopt_without_server_now_keeps_the_raw_timestamp() {
        let mut t = timing();
        t.adopt_server("s", NOW - 5_000.0, None, NOW);
        assert_eq!(t.started_at("s"), Some(NOW - 5_000.0));
    }

    #[test]
    fn adopt_rejects_implausible_starts() {
        let mut t = timing();
        t.adopt_server("old", NOW - 25.0 * 3_600_000.0, Some(NOW), NOW);
        t.adopt_server("future", NOW + 120_000.0, Some(NOW), NOW);
        t.adopt_server("nan", f64::NAN, Some(NOW), NOW);
        assert!(
            ["old", "future", "nan"]
                .iter()
                .all(|i| t.started_at(i).is_none())
        );
    }

    #[test]
    fn re_adopting_after_reload_keeps_the_same_logical_start() {
        let server_now = NOW;
        let mut t = timing();
        t.adopt_server("s", NOW - 15_000.0, Some(server_now), NOW);
        let first = t.started_at("s").unwrap();
        t.reset(NOW + 500.0);
        t.adopt_server("s", NOW - 15_000.0, Some(server_now), NOW + 500.0);
        assert!((t.started_at("s").unwrap() - first).abs() < 600.0);
    }

    #[test]
    fn busy_without_server_start_does_not_reset_an_adopted_one() {
        let mut t = timing();
        t.adopt_server("s", NOW - 30_000.0, Some(NOW), NOW);
        t.observe_active("s", NOW + 10_000.0);
        assert_eq!(t.started_at("s"), Some(NOW - 30_000.0));
    }

    #[test]
    fn settled_memory_is_bounded() {
        let mut t = timing();
        for i in 0..(SETTLED_LIMIT + 5) {
            let id = format!("s{i}");
            t.observe_active(&id, NOW);
            t.observe_settled(&id, NOW + 1.0);
        }
        assert_eq!(t.settled_ms("s0"), None);
        assert!(t.settled_ms(&format!("s{}", SETTLED_LIMIT + 4)).is_some());
    }

    #[test]
    fn format_matches_react() {
        let f = format_session_activity_duration;
        assert_eq!(f(0.0), "0s");
        assert_eq!(f(999.0), "0s");
        assert_eq!(f(7_400.0), "7s");
        assert_eq!(f(59_999.0), "59s");
        assert_eq!(f(60_000.0), "1m 0s");
        assert_eq!(f(83_000.0), "1m 23s");
        assert_eq!(f(59.0 * 60_000.0 + 59_000.0), "59m 59s");
        assert_eq!(f(3_600_000.0), "1h 0m");
        assert_eq!(f(3_600_000.0 + 2.0 * 60_000.0 + 33_000.0), "1h 2m");
        assert_eq!(f(25.0 * 3_600_000.0), "25h 0m");
        assert_eq!(f(-5_000.0), "0s");
    }
}
