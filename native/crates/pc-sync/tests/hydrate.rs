//! Port of the `hydrateSessionFromDetail` and `projectSession` cases in
//! `lib/pi/event-reducer.test.ts`, and the `mergeHydratedSession` cases in
//! `sync/pi-session-store-helpers.test.ts`.

mod common;

use common::*;
use pc_protocol::ToolState;
use pc_sync::{Lifecycle, Outcome, PartBody, Role};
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

#[test]
fn seeds_persisted_messages_and_rejects_covered_sequences() {
    let mut s = hydrated(
        5,
        json!([assistant(
            "m1",
            Some("u1"),
            "Hi",
            1000.0,
            json!([{"type": "text", "id": "p1", "index": 0, "text": "Hi"}]),
            json!({})
        )]),
        json!({}),
    );
    assert_eq!(t(&s).messages().len(), 1);
    assert_eq!(msg(&s, "m1").parent_id.as_deref(), Some("u1"));
    assert_eq!(
        s.apply_event(&ev("session.lifecycle", 5, json!({"state": "busy"})))
            .outcome,
        Outcome::Duplicate
    );
    assert_eq!(
        s.apply_event(&ev("session.lifecycle", 6, json!({"state": "busy"})))
            .outcome,
        Outcome::Applied
    );
}

#[test]
fn preserves_hydrated_tool_state() {
    let s = hydrated(
        0,
        json!([assistant(
            "m1",
            None,
            "done",
            1000.0,
            json!([{
                "id": "p1", "index": 0, "type": "tool", "toolCallId": "tc-1", "name": "bash",
                "state": "completed", "output": {"result": "ok"}, "endedAt": 1500,
            }]),
            json!({})
        )]),
        json!({}),
    );
    assert_eq!(tool(&s, "p1").state, ToolState::Completed);
}

#[test]
fn preserves_hydrated_file_parts_for_image_and_attachment_history() {
    let mut u = user("m1", "look", 1000.0);
    u["parts"] = json!([
        {"id": "m1:image:1", "index": 1, "type": "file", "mime": "image/png", "filename": "image.png", "url": "data:image/png;base64,AAA"},
        {"id": "m1:attachment:0", "index": 0, "type": "file", "filename": "notes.zip"},
    ]);
    let s = hydrated(0, json!([u]), json!({}));
    let PartBody::File(image) = &part(&s, "m1:image:1").body else {
        panic!()
    };
    assert_eq!(
        (image.mime.as_deref(), image.url.as_deref()),
        (Some("image/png"), Some("data:image/png;base64,AAA"))
    );
    let PartBody::File(zip) = &part(&s, "m1:attachment:0").body else {
        panic!()
    };
    assert_eq!(
        (zip.filename.as_deref(), zip.mime.as_deref()),
        (Some("notes.zip"), None)
    );
}

#[test]
fn restores_retry_metadata_from_an_in_flight_get_session() {
    let s = hydrated(
        11,
        json!([]),
        json!({"isStreaming": true, "lifecycle": "retry", "retry": {"attempt": 2, "next": 8000, "message": "provider unavailable"}}),
    );
    let retry = t(&s).lifecycle().retry().expect("retry");
    assert_eq!(
        (retry.attempt, retry.next, retry.message.as_deref()),
        (Some(2), Some(8000.0), Some("provider unavailable"))
    );
}

#[test]
fn restores_compaction_state_from_get_session() {
    let s = hydrated(
        12,
        json!([]),
        json!({"compaction": {"phase": "running", "reason": "manual", "startedAt": 1000}}),
    );
    assert_eq!(
        t(&s).compaction().map(|c| c.phase.as_str()),
        Some("running")
    );
}

#[test]
fn restores_live_streaming_ui_from_an_in_flight_get_session() {
    let s = hydrated(
        12,
        json!([
            user("u1", "run it", 1000.0),
            assistant(
                "m1",
                Some("u1"),
                "",
                1100.0,
                json!([{"id": "p1", "index": 0, "type": "tool", "toolCallId": "tc-1", "name": "bash", "state": "running", "startedAt": 1200}]),
                json!({})
            ),
        ]),
        json!({"isStreaming": true, "lifecycle": "busy"}),
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    assert!(t(&s).streaming_message_ids().iter().any(|id| id == "m1"));
    assert!(msg(&s, "m1").streaming);
    assert!(part(&s, "p1").streaming);
    assert_eq!(tool(&s, "p1").state, ToolState::Running);
}

#[test]
fn normalizes_hydrated_tool_timestamps_against_the_detail_server_clock() {
    let s = hydrated(
        12,
        json!([assistant(
            "m1",
            None,
            "",
            1100.0,
            json!([{"id": "p1", "index": 0, "type": "tool", "toolCallId": "tc-1", "name": "bash", "state": "running", "startedAt": 10000}]),
            json!({})
        )]),
        json!({"serverNow": 20000, "isStreaming": true, "lifecycle": "busy"}),
    );
    assert_eq!(tool(&s, "p1").started_at, Some(40000.0));
}

#[test]
fn marks_a_live_turn_busy_when_get_session_has_no_assistant_yet() {
    let s = hydrated(
        4,
        json!([user("u1", "run it", 1000.0)]),
        json!({"isStreaming": true, "lifecycle": "busy"}),
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    assert!(t(&s).streaming_message_ids().is_empty());
}

#[test]
fn resumes_delta_streaming_on_a_hydrated_message() {
    let mut s = hydrated(
        2,
        json!([assistant(
            "m1",
            None,
            "Hello",
            1000.0,
            json!([{"id": "m1:text:0", "index": 0, "type": "text", "text": "Hello"}]),
            json!({})
        )]),
        json!({}),
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            3,
            json!({"messageId": "m1", "partId": "m1:text:0", "contentIndex": 0, "delta": " world"}),
        )],
    );
    assert_eq!(part_text(&s, "m1:text:0").as_deref(), Some("Hello world"));
    assert!(part(&s, "m1:text:0").streaming);
    assert!(msg(&s, "m1").streaming);
    assert!(t(&s).streaming_message_ids().iter().any(|id| id == "m1"));
}

#[test]
fn reconciles_synthetic_sse_message_id_with_hydrated_session_entry() {
    let mut s = hydrated(
        2,
        json!([assistant(
            "entry_uuid_123",
            None,
            "Thinking...",
            1000.0,
            json!([{"id": "entry_uuid_123:text:0", "index": 0, "type": "text", "text": "Thinking..."}]),
            json!({})
        )]),
        json!({}),
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            3,
            json!({"messageId": "assistant-sess-1-4", "partId": "assistant-sess-1-4:text:0", "contentIndex": 0, "delta": " and answering"}),
        )],
    );
    assert_eq!(
        part_text(&s, "entry_uuid_123:text:0").as_deref(),
        Some("Thinking... and answering")
    );
    assert!(part(&s, "entry_uuid_123:text:0").streaming);
    apply(
        &mut s,
        &[ev(
            "session.tool.start",
            4,
            json!({"toolCallId": "tc-live", "partId": "assistant-sess-1-4:tool:tc-live", "messageId": "assistant-sess-1-4", "name": "bash", "state": "running", "input": {"command": "ls"}, "startedAt": 1200}),
        )],
    );
    assert_eq!(tool(&s, "assistant-sess-1-4:tool:tc-live").name, "bash");
    apply(
        &mut s,
        &[ev(
            "assistant.message.end",
            5,
            json!({"messageId": "assistant-sess-1-4", "text": "Thinking... and answering", "durationMs": 500}),
        )],
    );
    assert!(!msg(&s, "entry_uuid_123").streaming);
    assert_eq!(msg(&s, "entry_uuid_123").duration_ms, Some(500.0));
}

#[test]
fn aliases_a_synthetic_stream_user_onto_the_persisted_user_with_the_same_text() {
    let mut s = hydrated(
        2,
        json!([user("entry_user_1", "write a 500 words poem", 1000.0)]),
        json!({}),
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            3,
            json!({"messageId": "user-sess-1-3", "role": "user", "text": "write a 500 words poem", "startedAt": 1001}),
        )],
    );
    assert_eq!(t(&s).canonical_id("user-sess-1-3"), Some("entry_user_1"));
    assert_eq!(
        t(&s)
            .messages()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        1
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            4,
            json!({"messageId": "assistant-sess-1-4", "role": "assistant", "parentId": "user-sess-1-3", "startedAt": 1002}),
        )],
    );
    assert_eq!(
        t(&s).messages()[1].parent_id.as_deref(),
        Some("entry_user_1")
    );
}

#[test]
fn attaches_a_resumed_assistant_to_the_canonical_hydrated_user_turn() {
    let mut s = hydrated(
        10,
        json!([user("entry_user_1", "continue", 1000.0)]),
        json!({"isStreaming": true, "lifecycle": "busy"}),
    );
    apply(
        &mut s,
        &[
            ev(
                "assistant.message.start",
                11,
                json!({"messageId": "assistant-sess-1-11", "role": "assistant", "parentId": "user-sess-1-3", "startedAt": 1100}),
            ),
            ev(
                "assistant.message.end",
                12,
                json!({"messageId": "assistant-sess-1-11", "text": "", "thinking": "", "error": {"code": "ASSISTANT_ERROR", "message": "fixture upstream error"}}),
            ),
        ],
    );
    assert_eq!(
        msg(&s, "assistant-sess-1-11").parent_id.as_deref(),
        Some("entry_user_1")
    );
}

#[test]
fn does_not_alias_a_second_send_of_the_same_text_after_a_completed_assistant() {
    let mut s = hydrated(
        4,
        json!([
            user("entry_user_1", "hello", 1000.0),
            assistant(
                "entry_asst_1",
                None,
                "hi",
                1100.0,
                json!([{"id": "entry_asst_1:text:0", "index": 0, "type": "text", "text": "hi"}]),
                json!({"durationMs": 80})
            ),
        ]),
        json!({}),
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            5,
            json!({"messageId": "user-sess-1-5", "role": "user", "text": "hello", "startedAt": 2000}),
        )],
    );
    assert_eq!(t(&s).canonical_id("user-sess-1-5"), Some("user-sess-1-5"));
    assert_eq!(
        t(&s)
            .messages()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        2
    );
}

#[test]
fn aliases_a_replayed_synthetic_user_even_when_completed_assistant_history_follows_it() {
    let mut s = hydrated(
        4,
        json!([
            user("entry_user_1", "find the biggest codebase", 1000.0),
            assistant(
                "entry_asst_1",
                Some("entry_user_1"),
                "checking",
                1100.0,
                json!([{"id": "entry_asst_1:text:0", "index": 0, "type": "text", "text": "checking"}]),
                json!({"durationMs": 80})
            ),
        ]),
        json!({}),
    );
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            5,
            json!({"messageId": "user-sess-1-5", "role": "user", "text": "find the biggest codebase", "startedAt": 1001}),
        )],
    );
    assert_eq!(t(&s).canonical_id("user-sess-1-5"), Some("entry_user_1"));
    assert_eq!(
        t(&s)
            .messages()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        1
    );
}

#[test]
fn hides_an_empty_intermediate_assistant_error_after_the_same_turn_recovers() {
    let s = hydrated(
        5,
        json!([
            user("u1", "inspect", 1000.0),
            assistant(
                "a-error",
                Some("u1"),
                "",
                1100.0,
                json!([]),
                json!({"error": {"code": "ASSISTANT_ERROR", "message": "temporary provider failure"}})
            ),
            assistant(
                "a-ok",
                Some("u1"),
                "Recovered",
                1200.0,
                json!([{"id": "a-ok:text:0", "index": 0, "type": "text", "text": "Recovered"}]),
                json!({"durationMs": 100})
            ),
        ]),
        json!({}),
    );
    let visible: Vec<&str> = t(&s).visible_messages().map(|m| m.id.as_str()).collect();
    assert_eq!(visible, ["u1", "a-ok"]);
}

#[test]
fn keeps_an_unrecovered_terminal_assistant_error_visible() {
    let s = hydrated(
        3,
        json!([
            user("u1", "inspect", 1000.0),
            assistant(
                "a-error",
                Some("u1"),
                "",
                1100.0,
                json!([]),
                json!({"error": {"code": "ASSISTANT_ERROR", "message": "provider failed"}})
            ),
        ]),
        json!({}),
    );
    let visible: Vec<&str> = t(&s).visible_messages().map(|m| m.id.as_str()).collect();
    assert_eq!(visible, ["u1", "a-error"]);
}

#[test]
fn carries_usage_and_tool_render_lines_from_the_detail() {
    let s = hydrated(
        10,
        json!([assistant(
            "a1",
            None,
            "ok",
            1.0,
            json!([{
                "id": "p-tool", "index": 0, "type": "tool", "toolCallId": "t1", "name": "subagent", "state": "completed",
                "render": {"call": ["subagent call"], "result": ["subagent result"], "resultExpanded": ["subagent result", "extended details"]},
            }]),
            json!({"model": {"providerId": "test", "modelId": "model"}, "usage": {"input": 100, "output": 50, "cacheRead": 10, "cacheWrite": 5, "totalTokens": 165, "cost": {"input": 0.001, "output": 0.002, "cacheRead": 0.0001, "cacheWrite": 0.0002, "total": 0.0033}}})
        )]),
        json!({}),
    );
    assert_eq!(msg(&s, "a1").usage.map(|u| u.total_tokens), Some(165.0));
    let render = tool(&s, "p-tool").render.clone().expect("render");
    assert_eq!(render.result_expanded.map(|r| r.len()), Some(2));
}

#[test]
fn keeps_the_live_model_and_thinking_over_the_last_assistant_turn() {
    let s = hydrated(
        8,
        json!([
            user("u1", "hi", 1.0),
            assistant(
                "a1",
                None,
                "ok",
                2.0,
                json!([]),
                json!({"model": {"providerId": "anthropic", "modelId": "sonnet"}, "thinkingLevel": "high"})
            ),
        ]),
        json!({"session": {"model": {"providerId": "openai", "modelId": "gpt-5"}, "thinking": "low"}}),
    );
    assert_eq!(t(&s).model().map(|m| m.model_id.as_str()), Some("gpt-5"));
    assert_eq!(t(&s).thinking().map(|t| t.as_str()), Some("low"));
}

#[test]
fn fills_a_missing_live_model_and_thinking_from_the_last_assistant_turn() {
    let s = hydrated(
        8,
        json!([assistant(
            "a1",
            None,
            "ok",
            2.0,
            json!([]),
            json!({"model": {"providerId": "anthropic", "modelId": "sonnet"}, "thinkingLevel": "high"})
        )]),
        json!({}),
    );
    assert_eq!(t(&s).model().map(|m| m.model_id.as_str()), Some("sonnet"));
    assert_eq!(t(&s).thinking().map(|t| t.as_str()), Some("high"));
}
