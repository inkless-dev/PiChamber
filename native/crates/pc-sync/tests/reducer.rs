//! Port of `packages/ui/src/lib/pi/event-reducer.test.ts` (`applyPiEvent`,
//! `applyPiEvents`, extension model choices, `session.lifecycle`, Pi usage)
//! and `event-reducer-running-command.test.ts`, run through the store.

mod common;

use common::*;
use pc_sync::{Lifecycle, Outcome, PartBody, Role};
use serde_json::{Value, json};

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

#[test]
fn extension_statuses_and_widgets_keep_arrival_order() {
    let mut s = store();
    let status = |key: &str, text: Option<&str>| match text {
        Some(text) => json!({"key": key, "text": text}),
        None => json!({"key": key}),
    };
    let widget = |key: &str, lines: Value| json!({"key": key, "lines": lines});
    apply(
        &mut s,
        &[
            ev("extension.status", 1, status("zeta", Some("1"))),
            ev("extension.status", 2, status("alpha", Some("2"))),
            // An update keeps its place; a clear removes; a new key goes last.
            ev("extension.status", 3, status("zeta", Some("3"))),
            ev("extension.status", 4, status("mid", Some("4"))),
            ev("extension.status", 5, status("alpha", None)),
            ev("extension.status", 6, status("alpha", Some("5"))),
            ev("extension.widget", 7, widget("w-z", json!(["a"]))),
            ev("extension.widget", 8, widget("w-a", json!(["b"]))),
            ev("extension.widget", 9, widget("w-z", json!(["c"]))),
            ev("extension.widget", 10, widget("w-m", json!(["d"]))),
            ev("extension.widget", 11, widget("w-a", json!([]))),
        ],
    );
    let ext = t(&s).extensions();
    assert_eq!(
        ext.statuses.keys().collect::<Vec<_>>(),
        ["zeta", "mid", "alpha"]
    );
    assert_eq!(ext.statuses.get("zeta").map(String::as_str), Some("3"));
    assert_eq!(ext.widgets.keys().collect::<Vec<_>>(), ["w-z", "w-m"]);
    assert_eq!(ext.widgets.get("w-z").unwrap().lines, ["c"]);
}

#[test]
fn snapshot_statuses_and_widgets_keep_the_snapshot_order() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "session.snapshot",
            1,
            json!({"snapshot": {
                "sessionId": SID, "directory": "/work", "lastSequence": 1, "lifecycle": "idle", "isStreaming": false,
                "extensionStatuses": [{"key": "z", "text": "1"}, {"key": "a", "text": "2"}],
                "extensionWidgets": [
                    {"key": "y", "lines": ["1"]}, {"key": "b", "lines": ["2"]}
                ],
            }}),
        )],
    );
    let ext = t(&s).extensions();
    assert_eq!(ext.statuses.keys().collect::<Vec<_>>(), ["z", "a"]);
    assert_eq!(ext.widgets.keys().collect::<Vec<_>>(), ["y", "b"]);
}

fn panel(id: &str, title: &str, body: Value) -> Value {
    json!({"id": id, "title": title, "body": body})
}

fn panel_ids(s: &pc_sync::Store) -> Vec<String> {
    t(s).extensions().panels.keys().map(str::to_owned).collect()
}

#[test]
fn extension_panels_set_replace_keep_their_place_and_remove() {
    let mut s = store();
    let changes = s.apply_event(&ev(
        "extension.panel",
        1,
        json!({"panel": panel("zeta", "Z", json!({"blocks": []}))}),
    ));
    // The UI redraws: the session's summary version moved.
    let change = changes.session(SID).expect("session change");
    assert!(!change.text_only);
    apply(
        &mut s,
        &[
            ev(
                "extension.panel",
                2,
                json!({"panel": panel("alpha", "A", json!({}))}),
            ),
            ev(
                "extension.panel",
                3,
                json!({"panel": panel("zeta", "Z2", json!({}))}),
            ),
        ],
    );
    assert_eq!(panel_ids(&s), ["zeta", "alpha"]);
    assert_eq!(t(&s).extensions().panels.get("zeta").unwrap().title, "Z2");
    // An identical event is no change.
    let again = s.apply_event(&ev(
        "extension.panel",
        4,
        json!({"panel": panel("zeta", "Z2", json!({}))}),
    ));
    assert!(again.sessions.is_empty());
    // An invalid id or blank title never lands.
    apply(
        &mut s,
        &[
            ev(
                "extension.panel",
                5,
                json!({"panel": panel("Bad Id", "x", json!({}))}),
            ),
            ev(
                "extension.panel",
                6,
                json!({"panel": panel("ok", " \u{a0} ", json!({}))}),
            ),
        ],
    );
    assert_eq!(panel_ids(&s), ["zeta", "alpha"]);
    // Removal, and removing what is gone.
    let removed = s.apply_event(&ev(
        "extension.panel",
        7,
        json!({"id": "zeta", "removed": true}),
    ));
    assert!(removed.session(SID).is_some());
    let gone = s.apply_event(&ev(
        "extension.panel",
        8,
        json!({"id": "zeta", "removed": true}),
    ));
    assert!(gone.sessions.is_empty());
    assert_eq!(panel_ids(&s), ["alpha"]);
}

#[test]
fn extension_panel_keep_body_and_keep_html_follow_react() {
    let mut s = store();
    apply(
        &mut s,
        &[ev(
            "extension.panel",
            1,
            json!({"panel": panel("crew", "Crew", json!({"blocks": [{"type": "text"}], "data": {"n": 1}}))}),
        )],
    );
    // Header only: the body stays.
    apply(
        &mut s,
        &[ev(
            "extension.panel",
            2,
            json!({"panel": {"id": "crew", "title": "Crew 2", "badge": "3"}, "keepBody": true}),
        )],
    );
    let kept = t(&s).extensions().panels.get("crew").unwrap().clone();
    assert_eq!(kept.title, "Crew 2");
    let body = kept.body.expect("body kept");
    assert_eq!(body.blocks.as_ref().map(Vec::len), Some(1));
    assert_eq!(body.data, Some(json!({"n": 1})));

    // keepHtml with no page here: dropped.
    let dropped = s.apply_event(&ev(
        "extension.panel",
        3,
        json!({"panel": panel("crew", "Crew 3", json!({"data": {"n": 2}})), "keepHtml": true}),
    ));
    assert!(dropped.sessions.is_empty());
    assert_eq!(
        t(&s).extensions().panels.get("crew").unwrap().title,
        "Crew 2"
    );

    // A page, then new data over the kept page.
    apply(
        &mut s,
        &[
            ev(
                "extension.panel",
                4,
                json!({"panel": panel("crew", "Crew", json!({"html": "<p>hi</p>", "data": {"n": 1}}))}),
            ),
            ev(
                "extension.panel",
                5,
                json!({"panel": panel("crew", "Crew", json!({"data": {"n": 2}})), "keepHtml": true}),
            ),
        ],
    );
    let body = t(&s)
        .extensions()
        .panels
        .get("crew")
        .unwrap()
        .body
        .clone()
        .unwrap();
    assert_eq!(body.html.as_deref(), Some("<p>hi</p>"));
    assert_eq!(body.data, Some(json!({"n": 2})));
    assert!(body.blocks.is_none());

    // keepBody with no previous panel: the header stands alone.
    apply(
        &mut s,
        &[ev(
            "extension.panel",
            6,
            json!({"panel": {"id": "new", "title": "New"}, "keepBody": true}),
        )],
    );
    assert_eq!(panel_ids(&s), ["crew", "new"]);
}

#[test]
fn a_snapshot_replaces_panels_and_an_absent_list_keeps_them() {
    let mut s = store();
    apply(
        &mut s,
        &[
            ev(
                "extension.panel",
                1,
                json!({"panel": panel("old", "Old", json!({}))}),
            ),
            ev(
                "session.snapshot",
                2,
                json!({"snapshot": {
                    "sessionId": SID, "directory": "/work", "lastSequence": 1, "lifecycle": "idle", "isStreaming": false,
                    "extensionPanels": [
                        panel("b", "B", json!({})), panel("a", "A", json!({})),
                        panel("BAD", "x", json!({})), panel("b", "B2", json!({})),
                    ],
                }}),
            ),
        ],
    );
    assert_eq!(panel_ids(&s), ["b", "a"]);
    assert_eq!(t(&s).extensions().panels.get("b").unwrap().title, "B2");
    // No list: untouched.
    apply(
        &mut s,
        &[ev(
            "session.snapshot",
            3,
            json!({"snapshot": {"sessionId": SID, "directory": "/work", "lastSequence": 1, "lifecycle": "idle", "isStreaming": false}}),
        )],
    );
    assert_eq!(panel_ids(&s), ["b", "a"]);
    // An empty list is the whole set.
    apply(
        &mut s,
        &[ev(
            "session.snapshot",
            4,
            json!({"snapshot": {"sessionId": SID, "directory": "/work", "lastSequence": 1, "lifecycle": "idle", "isStreaming": false, "extensionPanels": []}}),
        )],
    );
    assert!(panel_ids(&s).is_empty());
}

fn dialog(request_id: &str) -> Value {
    json!({"requestId": request_id, "method": "confirm", "title": "Sure?"})
}

fn dialog_ids(s: &pc_sync::Store) -> Vec<String> {
    t(s).extensions()
        .dialogs
        .iter()
        .map(|d| d.request_id.clone())
        .collect()
}

#[test]
fn dismissing_an_answered_dialog_locally_survives_the_daemons_dismiss() {
    let mut s = store();
    apply(
        &mut s,
        &[
            ev("extension.dialog", 1, dialog("r1")),
            ev("extension.dialog", 2, dialog("r2")),
        ],
    );
    let changes = s.dismiss_dialog(SID, "r1");
    let change = changes.session(SID).expect("session change");
    assert!(!change.text_only);
    assert_eq!(dialog_ids(&s), ["r2"]);
    // Dismissing again, an unknown id or an unknown session changes nothing.
    assert!(s.dismiss_dialog(SID, "r1").is_empty());
    assert!(s.dismiss_dialog(SID, "nope").is_empty());
    assert!(s.dismiss_dialog("other", "r2").is_empty());
    // The daemon's own dismiss later is a no-op.
    let late = s.apply_event(&ev(
        "extension.dialog.dismiss",
        3,
        json!({"requestId": "r1", "reason": "answered"}),
    ));
    assert!(late.sessions.is_empty());
    assert_eq!(dialog_ids(&s), ["r2"]);
    // A re-sent dialog under a new request id still shows.
    apply(&mut s, &[ev("extension.dialog", 4, dialog("r1b"))]);
    assert_eq!(dialog_ids(&s), ["r2", "r1b"]);
}

#[test]
fn only_lifecycle_events_stub_a_catalog_row() {
    // `lifecycleFromEvent`: a starting session's extension controls may carry the server's
    // default folder, so they leave the row to the detail or the list.
    let mut s = store();
    let toggle = json!({"control": {"id": "plan", "kind": "toggle", "label": "Plan", "command": "c", "value": false}});
    apply(&mut s, &[ev("extension.control", 1, toggle)]);
    assert!(s.catalog().get(SID).is_none());
    assert_eq!(t(&s).extensions().controls.len(), 1);
    apply(
        &mut s,
        &[ev("session.lifecycle", 2, json!({"state": "busy"}))],
    );
    assert_eq!(
        s.catalog().get(SID).map(|e| e.directory.as_str()),
        Some("/work")
    );
}
