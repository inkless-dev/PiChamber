//! Port of the `mergeHydratedSession` cases in
//! `sync/pi-session-store-helpers.test.ts`, plus append-epoch inheritance.

mod common;

use common::*;
use pc_sync::hydrate::{merge_hydrated, transcript_from_detail};
use pc_sync::{Lifecycle, OlderPages};
use serde_json::json;

fn hydrated(
    last_sequence: i64,
    messages: serde_json::Value,
    extra: serde_json::Value,
) -> pc_sync::Store {
    let mut s = store();
    s.apply_detail(&detail(last_sequence, messages, extra))
        .expect("detail");
    s
}

fn tr(
    last_sequence: i64,
    messages: serde_json::Value,
    extra: serde_json::Value,
) -> pc_sync::Transcript {
    transcript_from_detail(&detail(last_sequence, messages, extra), 0.0)
}

#[test]
fn preserves_loaded_older_pages_when_a_reconnect_refreshes_a_bounded_tail() {
    let existing = tr(
        5,
        json!([user("old", "old", 1.0)]),
        json!({"hasMoreBefore": false}),
    );
    let fetched = tr(
        5,
        json!([user("new", "new", 2.0)]),
        json!({"hasMoreBefore": true, "beforeCursor": "new"}),
    );
    let merged = merge_hydrated(fetched, &existing, false);
    let ids: Vec<&str> = merged.messages().iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["old", "new"]);
    assert_eq!(*merged.older(), OlderPages::Complete);
}

#[test]
fn preserves_an_older_paged_tool_result_across_reconnect_tail_hydration() {
    let existing = tr(
        4,
        json!([assistant(
            "assistant-old",
            None,
            "",
            1.0,
            json!([{"id": "assistant-old:tool:call-1", "index": 0, "type": "tool", "toolCallId": "call-1", "name": "read", "output": "complete output", "state": "completed"}]),
            json!({})
        )]),
        json!({"hasMoreBefore": false}),
    );
    let fetched = tr(
        5,
        json!([user("user-new", "new", 2.0)]),
        json!({"hasMoreBefore": true, "beforeCursor": "user-new"}),
    );
    let merged = merge_hydrated(fetched, &existing, false);
    let tool = merged
        .message("assistant-old")
        .and_then(|m| m.part("assistant-old:tool:call-1"))
        .and_then(|p| p.tool())
        .expect("tool");
    assert_eq!(tool.output, Some(json!("complete output")));
    assert_eq!(*merged.older(), OlderPages::Complete);
}

#[test]
fn merges_hydrated_session_preserving_live_turn_state() {
    let fetched = tr(5, json!([]), json!({}));
    let existing = tr(7, json!([]), json!({"lifecycle": "busy"}));
    let merged = merge_hydrated(fetched, &existing, false);
    assert_eq!(*merged.lifecycle(), Lifecycle::BUSY);
    assert_eq!(merged.last_sequence(), 7);
}

#[test]
fn keeps_live_notices_when_hydrating_a_resident_with_no_transcript_yet() {
    let mut s = hydrated(5, json!([]), json!({}));
    apply(
        &mut s,
        &[ev(
            "extension.notify",
            6,
            json!({"id": "n1", "message": "Mode switched", "level": "info", "createdAt": 1}),
        )],
    );
    s.apply_detail(&detail(6, json!([]), json!({}))).unwrap();
    assert_eq!(t(&s).messages().len(), 0);
    assert_eq!(
        t(&s)
            .extensions()
            .notices
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        ["n1"]
    );
}

#[test]
fn keeps_a_live_mode_status_when_stale_hydration_catches_the_first_prompt() {
    let existing = tr(
        7,
        json!([]),
        json!({"lifecycle": "busy", "extensionStatuses": [{"key": "mode", "text": "mode:balance/max"}]}),
    );
    let fetched = tr(5, json!([]), json!({}));
    let merged = merge_hydrated(fetched, &existing, false);
    assert_eq!(
        merged.extensions().statuses.get("mode").map(String::as_str),
        Some("mode:balance/max")
    );
}

#[test]
fn keeps_a_running_command_with_the_lifecycle_it_arrived_with() {
    let live = tr(
        7,
        json!([]),
        json!({"lifecycle": "busy", "command": "/panel"}),
    );
    assert_eq!(live.lifecycle().running_command(), Some("/panel"));
    let older = tr(5, json!([]), json!({"lifecycle": "busy"}));
    let kept = merge_hydrated(older.clone(), &live, false);
    assert_eq!(kept.lifecycle().running_command(), Some("/panel"));
    let settled = merge_hydrated(tr(9, json!([]), json!({"lifecycle": "idle"})), &live, false);
    assert_eq!(*settled.lifecycle(), Lifecycle::Idle);
    let mut idle = tr(11, json!([]), json!({}));
    assert_eq!(*idle.lifecycle(), Lifecycle::Idle);
    idle = merge_hydrated(live, &idle, false);
    assert_eq!(*idle.lifecycle(), Lifecycle::Idle);
    assert_eq!(idle.lifecycle().running_command(), None);
}

#[test]
fn a_settled_detail_at_or_past_the_cursor_settles_a_missed_busy_turn() {
    let existing = tr(
        7,
        json!([assistant(
            "a1",
            None,
            "par",
            1.0,
            json!([{"id": "a1:text:0", "index": 0, "type": "text", "text": "par"}]),
            json!({})
        )]),
        json!({"lifecycle": "busy", "isStreaming": true}),
    );
    let fetched = tr(
        9,
        json!([assistant(
            "a1",
            None,
            "partial and done",
            1.0,
            json!([{"id": "a1:text:0", "index": 0, "type": "text", "text": "partial and done"}]),
            json!({"durationMs": 5})
        )]),
        json!({}),
    );
    let merged = merge_hydrated(fetched.clone(), &existing, false);
    assert_eq!(*merged.lifecycle(), Lifecycle::Idle);
    assert_eq!(
        merged.message("a1").map(|m| m.text.as_str()),
        Some("partial and done")
    );
    // ... unless this client has a send the daemon has not yet taken.
    let pending = merge_hydrated(fetched, &existing, true);
    assert_eq!(*pending.lifecycle(), Lifecycle::BUSY);
}

#[test]
fn hydration_that_extends_a_shown_part_keeps_its_append_epoch() {
    let existing = tr(
        7,
        json!([assistant(
            "a1",
            None,
            "",
            1.0,
            json!([{"id": "a1:text:0", "index": 0, "type": "text", "text": "Hello"}]),
            json!({})
        )]),
        json!({}),
    );
    let before = existing
        .message("a1")
        .unwrap()
        .part("a1:text:0")
        .unwrap()
        .text()
        .unwrap()
        .epoch();
    let fetched = tr(
        9,
        json!([assistant(
            "a1",
            None,
            "",
            1.0,
            json!([{"id": "a1:text:0", "index": 0, "type": "text", "text": "Hello world"}]),
            json!({})
        )]),
        json!({}),
    );
    let merged = merge_hydrated(fetched, &existing, false);
    let after = merged
        .message("a1")
        .unwrap()
        .part("a1:text:0")
        .unwrap()
        .text()
        .unwrap()
        .epoch();
    assert_eq!(before.epoch, after.epoch);
    assert!(after.generation > before.generation);
    let rewritten = tr(
        9,
        json!([assistant(
            "a1",
            None,
            "",
            1.0,
            json!([{"id": "a1:text:0", "index": 0, "type": "text", "text": "Goodbye"}]),
            json!({})
        )]),
        json!({}),
    );
    let merged = merge_hydrated(rewritten, &existing, false);
    assert_ne!(
        merged
            .message("a1")
            .unwrap()
            .part("a1:text:0")
            .unwrap()
            .text()
            .unwrap()
            .epoch()
            .epoch,
        before.epoch
    );
    assert!(merged.version() >= existing.version());
}
