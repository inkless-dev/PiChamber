//! Port of `packages/ui/src/lib/pi/event-reducer.test.ts` (`applyPiEvent`,
//! `applyPiEvents`, extension model choices, `session.lifecycle`, Pi usage)
//! and `event-reducer-running-command.test.ts`, run through the store.

mod common;

use common::*;
use pc_sync::{Lifecycle, Outcome, PartBody, Role};
use serde_json::json;

#[test]
fn rejects_out_of_order_events_without_applying_them() {
    let mut s = store();
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    let out = s.apply_event(&ev("session.lifecycle", 1, json!({"state": "idle"})));
    assert_eq!(out.outcome, Outcome::Duplicate);
    assert!(out.sessions.is_empty());
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
}

#[test]
fn hydrates_a_user_message_from_its_non_streaming_start_event() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({"messageId": "u1", "role": "user", "text": "hello Pi", "startedAt": 1000}),
        )],
    );
    let m = msg(&s, "u1");
    assert_eq!(m.role, Role::User);
    assert_eq!(m.text, "hello Pi");
    assert!(!m.streaming);
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
}

#[test]
fn renders_prompt_time_files_on_the_live_user_message_before_hydration() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({
                "messageId": "user-sess-1-1", "role": "user", "text": "look", "startedAt": 1000,
                "files": [{"type": "file", "id": "user-sess-1-1:file:0", "index": 0, "mime": "image/png", "filename": "image.png"}],
            }),
        )],
    );
    let file = part(&s, "user-sess-1-1:file:0");
    match &file.body {
        PartBody::File(f) => {
            assert_eq!(f.mime.as_deref(), Some("image/png"));
            assert_eq!(f.filename.as_deref(), Some("image.png"));
            assert_eq!(f.url, None);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn preserves_the_user_message_parent_for_an_assistant_turn() {
    let mut s = store();
    apply(&mut s, &[assistant_start(1)]);
    assert_eq!(msg(&s, "m1").parent_id.as_deref(), Some("u1"));
}

#[test]
fn keeps_retry_metadata_visible_and_resumes_the_recovered_stream_in_the_same_turn() {
    let mut s = store();
    apply(
        &mut s,
        &[
            ev(
                "assistant.message.start",
                1,
                json!({"messageId": "u1", "role": "user", "text": "recover", "startedAt": 1000}),
            ),
            ev(
                "assistant.message.start",
                2,
                json!({"messageId": "a-failed", "role": "assistant", "parentId": "u1", "startedAt": 1100}),
            ),
            ev(
                "assistant.message.delta",
                3,
                json!({"messageId": "a-failed", "contentIndex": 0, "delta": "partial"}),
            ),
            ev(
                "assistant.message.end",
                4,
                json!({"messageId": "a-failed", "text": "partial", "error": {"code": "ASSISTANT_ERROR", "message": "Rate limit exceeded"}}),
            ),
        ],
    );
    // An errored end keeps live ownership until retry or a terminal lifecycle.
    assert_eq!(
        t(&s).streaming_assistant().map(|m| m.id.as_str()),
        Some("a-failed")
    );

    apply(
        &mut s,
        &[ev(
            "session.lifecycle",
            5,
            json!({"state": "retry", "attempt": 1, "next": 5000, "message": "Rate limit exceeded"}),
        )],
    );
    let retry = t(&s).lifecycle().retry().cloned().expect("retry");
    assert_eq!(
        (retry.attempt, retry.next, retry.message.as_deref()),
        (Some(1), Some(5000.0), Some("Rate limit exceeded"))
    );
    assert_eq!(
        t(&s).streaming_assistant().map(|m| m.id.as_str()),
        Some("a-failed")
    );

    // Pi's preparatory busy frame keeps the retry notice.
    apply(
        &mut s,
        &[ev("session.lifecycle", 6, json!({"state": "busy"}))],
    );
    assert_eq!(t(&s).lifecycle().retry(), Some(&retry));

    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            7,
            json!({"messageId": "a-recovered", "role": "assistant", "parentId": "u1", "startedAt": 2100}),
        )],
    );
    assert_eq!(t(&s).lifecycle().retry(), Some(&retry));
    assert_eq!(
        t(&s).streaming_assistant().map(|m| m.id.as_str()),
        Some("a-recovered")
    );

    apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            8,
            json!({"messageId": "a-recovered", "partId": "a-recovered:text:0", "contentIndex": 0, "delta": "Recovered"}),
        )],
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    assert_eq!(
        t(&s).streaming_assistant().map(|m| m.id.as_str()),
        Some("a-recovered")
    );
    assert_eq!(
        part_text(&s, "a-recovered:text:0").as_deref(),
        Some("Recovered")
    );
    let assistants: Vec<&str> = t(&s)
        .messages()
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(assistants, ["a-failed", "a-recovered"]);
    assert!(
        t(&s)
            .messages()
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .all(|m| m.parent_id.as_deref() == Some("u1"))
    );
}

#[test]
fn keeps_authoritative_compaction_progress_and_completion_details() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "session.compaction",
            1,
            json!({"phase": "running", "reason": "threshold", "startedAt": 1000}),
        )],
    );
    let c = t(&s).compaction().expect("compaction");
    assert_eq!((c.phase.as_str(), c.started_at), ("running", Some(1000.0)));
    apply(
        &mut s,
        &[ev(
            "session.compaction",
            2,
            json!({
                "phase": "completed", "reason": "threshold", "startedAt": 1000, "completedAt": 2000,
                "tokensBefore": 120000, "estimatedTokensAfter": 24000, "willRetry": false,
            }),
        )],
    );
    let c = t(&s).compaction().expect("compaction");
    assert_eq!(c.phase.as_str(), "completed");
    assert_eq!(
        (
            c.completed_at,
            c.tokens_before,
            c.estimated_tokens_after,
            c.will_retry
        ),
        (Some(2000.0), Some(120000.0), Some(24000.0), Some(false))
    );
}

#[test]
fn assembles_canonical_assistant_message_and_thinking_deltas() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "Hello, "}),
            ),
            ev(
                "assistant.thinking.delta",
                3,
                json!({"messageId": "m1", "contentIndex": 1, "delta": "thoughtful "}),
            ),
            ev(
                "assistant.message.delta",
                4,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "world!"}),
            ),
            ev(
                "assistant.thinking.delta",
                5,
                json!({"messageId": "m1", "contentIndex": 1, "delta": "analysis"}),
            ),
            ev(
                "assistant.message.end",
                6,
                json!({"messageId": "m1", "text": "Hello, world!", "thinking": "thoughtful analysis"}),
            ),
        ],
    );
    let m = msg(&s, "m1");
    assert_eq!(m.text, "Hello, world!");
    assert_eq!(m.thinking, "thoughtful analysis");
    assert!(!m.streaming);
    assert_eq!(part_text(&s, "m1:text").as_deref(), Some("Hello, world!"));
    assert_eq!(
        part_text(&s, "m1:thinking").as_deref(),
        Some("thoughtful analysis")
    );
}

#[test]
fn merges_overlapping_and_cumulative_deltas_instead_of_stuttering_markdown() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "Let"}),
            ),
            ev(
                "assistant.message.delta",
                3,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "Let me look"}),
            ),
            ev(
                "assistant.thinking.delta",
                4,
                json!({"messageId": "m1", "contentIndex": 1, "delta": "Let me look at the tests"}),
            ),
            ev(
                "assistant.thinking.delta",
                5,
                json!({"messageId": "m1", "contentIndex": 1, "delta": " me look at the tests and documentation"}),
            ),
        ],
    );
    assert_eq!(part_text(&s, "m1:text").as_deref(), Some("Let me look"));
    assert_eq!(
        part_text(&s, "m1:thinking").as_deref(),
        Some("Let me look at the tests and documentation")
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.end",
            6,
            json!({"messageId": "m1", "text": "Let me look at the tests", "thinking": "Let me look at the tests and documentation"}),
        )],
    );
    assert_eq!(
        part_text(&s, "m1:text").as_deref(),
        Some("Let me look at the tests")
    );
    assert_eq!(msg(&s, "m1").text, "Let me look at the tests");
}

#[test]
fn session_updated_advances_sequence_without_changing_transcript_state() {
    let mut s = store();
    apply(&mut s, &[assistant_start(1)]);
    let before = msg(&s, "m1").clone();
    let version = t(&s).version();
    let changes = s.apply_event(&ev(
        "session.updated",
        2,
        json!({"title": "Fix the parser"}),
    ));
    assert_eq!(changes.outcome, Outcome::Applied);
    assert_eq!(s.cursor(SID), Some(2));
    assert_eq!(*msg(&s, "m1"), before);
    assert_eq!(t(&s).version(), version);
    assert_eq!(
        s.catalog().get(SID).and_then(|e| e.title.as_deref()),
        Some("Fix the parser")
    );
    assert!(changes.catalog_changed && changes.sessions.is_empty());
}

/// NOTE(diff) in `reducer::reduce_error`: failed retry attempts keep their
/// own errors (TypeScript clears them; the server keeps them).
#[test]
fn queue_model_and_thinking_events_update_session_state() {
    let mut s = store();
    apply(
        &mut s,
        &[
            ev("session.queue", 1, json!({"steering": 2, "followUp": 3})),
            ev(
                "session.model",
                2,
                json!({"model": {"providerId": "p", "modelId": "m"}}),
            ),
            ev("session.thinking", 3, json!({"thinking": "high"})),
        ],
    );
    let tr = t(&s);
    assert_eq!((tr.queue().steering, tr.queue().follow_up), (2, 3));
    assert_eq!(tr.model().map(|m| m.model_id.as_str()), Some("m"));
    assert_eq!(tr.thinking().map(|t| t.as_str()), Some("high"));
}

#[test]
fn records_the_sequence_of_a_model_an_extension_command_chose() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "session.model",
            1,
            json!({"model": {"providerId": "p", "modelId": "m"}}),
        )],
    );
    assert_eq!(t(&s).extension_model_sequence(), None);
    apply(
        &mut s,
        &[ev(
            "session.model",
            2,
            json!({"model": {"providerId": "p", "modelId": "m"}, "source": "extension"}),
        )],
    );
    assert_eq!(t(&s).extension_model_sequence(), Some(2));
    apply(
        &mut s,
        &[ev(
            "session.model",
            3,
            json!({"model": {"providerId": "p", "modelId": "n"}}),
        )],
    );
    assert_eq!(t(&s).extension_model_sequence(), Some(2));
}

#[test]
fn carries_a_choice_made_while_the_client_was_away_through_detail_and_snapshot() {
    let mut s = store();
    s.apply_detail(&detail(
        9,
        json!([]),
        json!({"session": {"extensionModelSequence": 7}}),
    ))
    .unwrap();
    assert_eq!(t(&s).extension_model_sequence(), Some(7));

    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "session.snapshot",
            4,
            json!({"snapshot": {
                "sessionId": SID, "directory": "/work", "lastSequence": 4, "isStreaming": false,
                "lifecycle": "idle", "extensionModelSequence": 3,
            }}),
        )],
    );
    assert_eq!(t(&s).extension_model_sequence(), Some(3));
}

#[test]
fn counts_applied_and_skipped_events_separately() {
    let mut s = store();
    let outcomes: Vec<Outcome> = [
        ev("session.lifecycle", 1, json!({"state": "busy"})),
        ev("session.lifecycle", 1, json!({"state": "idle"})),
        ev("session.lifecycle", 2, json!({"state": "idle"})),
    ]
    .iter()
    .map(|e| s.apply_event(e).outcome)
    .collect();
    assert_eq!(
        outcomes,
        [Outcome::Applied, Outcome::Duplicate, Outcome::Applied]
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Idle);
}

#[test]
fn preserves_unrelated_session_state() {
    let mut s = store();
    apply(
        &mut s,
        &[ev_for(
            "background",
            "session.lifecycle",
            1,
            json!({"state": "idle"}),
        )],
    );
    let background_version = s.transcript("background").unwrap().version();
    let changes = s.apply_all(&[
        assistant_start(2),
        ev(
            "assistant.message.delta",
            3,
            json!({"messageId": "m1", "contentIndex": 0, "delta": "token"}),
        ),
    ]);
    assert_eq!(
        s.transcript("background").unwrap().version(),
        background_version
    );
    assert!(changes.session("background").is_none());
    assert!(changes.session(SID).is_some());
}

#[test]
fn idle_clears_leftover_streaming_flags() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "Hi"}),
            ),
        ],
    );
    assert!(!t(&s).streaming_message_ids().is_empty());
    apply(
        &mut s,
        &[ev("session.lifecycle", 3, json!({"state": "idle"}))],
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Idle);
    assert!(t(&s).streaming_message_ids().is_empty());
    assert!(!msg(&s, "m1").streaming);
    // NOTE(diff): parts settle too.
    assert!(!part(&s, "m1:text").streaming);
}

fn sample_usage() -> serde_json::Value {
    json!({"input": 100, "output": 50, "cacheRead": 10, "cacheWrite": 5, "totalTokens": 165,
        "cost": {"input": 0.001, "output": 0.002, "cacheRead": 0.0001, "cacheWrite": 0.0002, "total": 0.0033}})
}

#[test]
fn message_end_attaches_usage_to_the_producing_assistant_message() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.end",
                2,
                json!({"messageId": "m1", "text": "ok", "durationMs": 100, "usage": sample_usage()}),
            ),
        ],
    );
    let usage = msg(&s, "m1").usage.expect("usage");
    assert_eq!(
        (
            usage.input,
            usage.output,
            usage.total_tokens,
            usage.cost.total
        ),
        (100.0, 50.0, 165.0, 0.0033)
    );
    assert_eq!(msg(&s, "m1").duration_ms, Some(100.0));
}

#[test]
fn message_end_without_usage_leaves_the_message_without_usage() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.end",
                2,
                json!({"messageId": "m1", "text": "ok", "durationMs": 100}),
            ),
        ],
    );
    assert!(msg(&s, "m1").usage.is_none());
}

#[test]
fn a_busy_frame_naming_a_command_sets_it_a_turn_starting_or_idle_clears_it() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "session.lifecycle",
            1,
            json!({"state": "busy", "command": "/panel"}),
        )],
    );
    assert_eq!(t(&s).lifecycle().running_command(), Some("/panel"));
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            2,
            json!({"messageId": "a1", "role": "assistant", "startedAt": 1}),
        )],
    );
    assert_eq!(t(&s).lifecycle().running_command(), None);
    apply(
        &mut s,
        &[
            ev(
                "session.lifecycle",
                3,
                json!({"state": "busy", "command": "/panel"}),
            ),
            ev("session.lifecycle", 4, json!({"state": "idle"})),
        ],
    );
    assert_eq!(t(&s).lifecycle().running_command(), None);
}

#[test]
fn a_snapshot_of_a_command_only_run_is_busy_without_a_streaming_reply() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.snapshot",
                2,
                json!({"snapshot": {"sessionId": SID, "directory": "/work", "lastSequence": 2,
            "isStreaming": false, "lifecycle": "busy", "command": "/panel"}}),
            ),
        ],
    );
    assert_eq!(t(&s).lifecycle().running_command(), Some("/panel"));
    assert!(t(&s).streaming_message_ids().is_empty());
    assert!(!msg(&s, "m1").streaming);
}

#[test]
fn delta_for_a_synthetic_id_lands_on_the_open_assistant() {
    let mut s = store();
    apply(&mut s, &[assistant_start(1)]);
    apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            2,
            json!({"messageId": "assistant-sess-1-9", "contentIndex": 0, "delta": "x"}),
        )],
    );
    assert_eq!(t(&s).canonical_id("assistant-sess-1-9"), Some("m1"));
    assert_eq!(part_text(&s, "m1:text").as_deref(), Some("x"));
}

#[test]
fn extension_controls_keep_the_server_order() {
    let mut s = store();
    let toggle = |id: &str, value: bool| json!({"control": {"id": id, "kind": "toggle", "label": id, "command": "c", "value": value}});
    apply(
        &mut s,
        &[
            ev("extension.control", 1, toggle("zeta", false)),
            ev("extension.control", 2, toggle("alpha", false)),
            // An update keeps its place; a removal drops it.
            ev("extension.control", 3, toggle("zeta", true)),
            ev("extension.control", 4, toggle("mid", false)),
            ev(
                "extension.control",
                5,
                json!({"id": "alpha", "removed": true}),
            ),
        ],
    );
    let ids: Vec<_> = t(&s)
        .extensions()
        .controls
        .iter()
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(ids, ["zeta", "mid"]);
}
