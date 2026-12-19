//! Tool, error and interruption cases of `lib/pi/event-reducer.test.ts`.

mod common;

use common::*;
use pc_protocol::ToolState;
use pc_sync::Lifecycle;
use serde_json::json;

#[test]
fn settles_thinking_as_soon_as_text_or_a_tool_starts_on_the_same_message() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.thinking.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "plan the change"}),
            ),
        ],
    );
    assert!(part(&s, "m1:thinking").streaming);
    apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            3,
            json!({"messageId": "m1", "contentIndex": 1, "delta": "Here is the answer."}),
        )],
    );
    assert!(!part(&s, "m1:thinking").streaming);
    assert!(part(&s, "m1:text").streaming);

    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.thinking.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "need a command"}),
            ),
            ev(
                "session.tool.start",
                3,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "input": {"cmd": "ls"}, "startedAt": 1500}),
            ),
        ],
    );
    assert!(!part(&s, "m1:thinking").streaming);
}

#[test]
fn tracks_canonical_tool_start_update_and_end() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.tool.start",
                2,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "input": {"cmd": "ls"}, "startedAt": 1500}),
            ),
            ev(
                "session.tool.update",
                3,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "input": {"cmd": "ls"}, "output": "partial", "startedAt": 1500}),
            ),
            ev(
                "session.tool.end",
                4,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "error", "error": "command failed", "isError": true, "endedAt": 2000}),
            ),
        ],
    );
    let tool = tool(&s, "p-tool");
    assert_eq!(tool.state, ToolState::Error);
    assert_eq!(tool.is_error, Some(true));
    assert_eq!(tool.error.as_deref(), Some("command failed"));
    assert_eq!(tool.input, Some(json!({"cmd": "ls"})));
    assert_eq!(
        (tool.started_at, tool.ended_at),
        (Some(1500.0), Some(2000.0))
    );
    assert!(!part(&s, "p-tool").streaming);
}

#[test]
fn normalizes_live_tool_timestamps_against_the_server_clock() {
    let mut s = store(); // client clock: 50_000
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.tool.start",
                2,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "startedAt": 10000, "serverNow": 20000}),
            ),
        ],
    );
    assert_eq!(tool(&s, "p-tool").started_at, Some(40000.0));
}

#[test]
fn tracks_tool_execution_started_after_assistant_message_end() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.end",
                2,
                json!({"messageId": "m1", "text": "Running tool", "thinking": "need to run tool", "continuing": true}),
            ),
        ],
    );
    assert!(t(&s).streaming_message_ids().iter().any(|id| id == "m1"));
    apply(
        &mut s,
        &[
            ev(
                "session.tool.start",
                3,
                json!({"toolCallId": "t1", "partId": "m1:tool:t1", "messageId": "m1", "name": "bash", "state": "running", "input": {"cmd": "pwd"}, "startedAt": 1000}),
            ),
            ev(
                "session.tool.end",
                4,
                json!({"toolCallId": "t1", "partId": "m1:tool:t1", "messageId": "m1", "name": "bash", "state": "completed", "output": "/workspace", "endedAt": 1200}),
            ),
        ],
    );
    let tool = tool(&s, "m1:tool:t1");
    assert_eq!(tool.state, ToolState::Completed);
    assert_eq!(tool.output, Some(json!("/workspace")));
    assert!(msg(&s, "m1").part("m1:tool:t1").is_some());
}

#[test]
fn preserves_earlier_tool_output_and_metadata_across_partial_updates() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.tool.start",
                2,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "startedAt": 1500}),
            ),
            ev(
                "session.tool.update",
                3,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "output": "chunk-1", "metadata": {"truncation": {"truncated": true}}}),
            ),
            ev(
                "session.tool.update",
                4,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "running", "output": "chunk-1 plus more"}),
            ),
            ev(
                "session.tool.end",
                5,
                json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "bash", "state": "completed", "endedAt": 2000}),
            ),
        ],
    );
    let tool = tool(&s, "p-tool");
    assert_eq!(tool.output, Some(json!("chunk-1 plus more")));
    assert_eq!(
        tool.metadata,
        Some(json!({"truncation": {"truncated": true}}))
    );
    assert_eq!(
        (tool.started_at, tool.ended_at),
        (Some(1500.0), Some(2000.0))
    );
    assert_eq!(tool.state, ToolState::Completed);
}

#[test]
fn session_error_completes_running_tools_on_the_interrupted_assistant() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.tool.start",
                2,
                json!({"toolCallId": "t1", "partId": "m1:tool:t1", "messageId": "m1", "name": "bash", "state": "running", "startedAt": 1000}),
            ),
            ev(
                "session.error",
                3,
                json!({"code": "ASSISTANT_ERROR", "message": "Stream ended without finish_reason"}),
            ),
        ],
    );
    assert!(!part(&s, "m1:tool:t1").streaming);
    assert_eq!(tool(&s, "m1:tool:t1").state, ToolState::Error);
    assert!(t(&s).streaming_message_ids().is_empty());
}

#[test]
fn merges_extension_tool_render_lines_across_start_update_and_end_phases() {
    let mut s = store();
    let tool_ev = |name: &str, seq: u64, extra: serde_json::Value| {
        let mut payload = json!({"toolCallId": "t1", "partId": "p-tool", "messageId": "m1", "name": "subagent", "state": "running"});
        for (k, v) in extra.as_object().unwrap() {
            payload[k] = v.clone();
        }
        ev(name, seq, payload)
    };
    apply(
        &mut s,
        &[
            assistant_start(1),
            tool_ev(
                "session.tool.start",
                2,
                json!({"render": {"call": ["Starting subagent..."]}, "startedAt": 1500}),
            ),
        ],
    );
    let render = |s: &pc_sync::Store| tool(s, "p-tool").render.clone().expect("render");
    assert_eq!(
        render(&s).call,
        Some(vec!["Starting subagent...".to_owned()])
    );
    apply(
        &mut s,
        &[tool_ev(
            "session.tool.update",
            3,
            json!({"output": "intermediate"}),
        )],
    );
    assert_eq!(
        render(&s).call,
        Some(vec!["Starting subagent...".to_owned()])
    );
    apply(
        &mut s,
        &[tool_ev(
            "session.tool.update",
            4,
            json!({"render": {"result": ["Working on task step 1"]}}),
        )],
    );
    assert_eq!(
        render(&s).result,
        Some(vec!["Working on task step 1".to_owned()])
    );
    assert_eq!(
        render(&s).call,
        Some(vec!["Starting subagent...".to_owned()])
    );
    apply(
        &mut s,
        &[tool_ev(
            "session.tool.end",
            5,
            json!({"state": "completed", "endedAt": 2000,
        "render": {"result": ["Completed subagent task"], "resultExpanded": ["Completed subagent task", "Details: 3 steps executed"]}}),
        )],
    );
    let r = render(&s);
    assert_eq!(r.call, Some(vec!["Starting subagent...".to_owned()]));
    assert_eq!(r.result, Some(vec!["Completed subagent task".to_owned()]));
    assert_eq!(r.result_expanded.map(|v| v.len()), Some(2));
}

// event-reducer-running-command.test.ts

#[test]
fn session_interrupted_marks_active_assistant_output_as_an_error() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.delta",
                2,
                json!({"messageId": "m1", "contentIndex": 0, "delta": "halfway"}),
            ),
            ev(
                "session.interrupted",
                3,
                json!({"reason": "daemon-crash", "streaming": true}),
            ),
        ],
    );
    let m = msg(&s, "m1");
    assert!(!m.streaming);
    assert_eq!(
        m.error.as_ref().map(|e| e.code.as_str()),
        Some("SESSION_INTERRUPTED")
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Interrupted);
}

#[test]
fn session_error_marks_active_assistant_output_and_lifecycle() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "session.error",
                2,
                json!({"code": "PROVIDER_AUTH_REQUIRED", "message": "missing api key"}),
            ),
        ],
    );
    let m = msg(&s, "m1");
    assert_eq!(
        m.error.as_ref().map(|e| e.code.as_str()),
        Some("PROVIDER_AUTH_REQUIRED")
    );
    assert!(!m.streaming);
    assert!(m.duration_ms.is_some_and(|d| d > 0.0));
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Error);
}

#[test]
fn session_error_shows_one_terminal_error_across_a_multi_message_tool_turn() {
    let mut s = store();
    apply(
        &mut s,
        &[
            assistant_start(1),
            ev(
                "assistant.message.end",
                2,
                json!({"messageId": "m1", "text": "Calling tools", "continuing": true}),
            ),
            ev(
                "assistant.message.start",
                3,
                json!({"messageId": "m2", "role": "assistant", "parentId": "u1", "startedAt": 2000}),
            ),
            ev(
                "session.error",
                4,
                json!({"code": "ASSISTANT_ERROR", "message": "The usage limit has been reached"}),
            ),
        ],
    );
    let errored: Vec<&str> = t(&s)
        .messages()
        .iter()
        .filter(|m| m.error.is_some())
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(errored, ["m2"]);
    assert!(!msg(&s, "m1").streaming && !msg(&s, "m2").streaming);
}

#[test]
fn session_error_keeps_the_errors_of_earlier_failed_attempts() {
    let mut s = store();
    let fail = json!({"code": "ASSISTANT_ERROR", "message": "overloaded"});
    apply(
        &mut s,
        &[
            ev(
                "assistant.message.start",
                1,
                json!({"messageId": "a1", "role": "assistant", "startedAt": 1000}),
            ),
            ev(
                "assistant.message.end",
                2,
                json!({"messageId": "a1", "text": "p", "error": fail}),
            ),
            ev(
                "session.lifecycle",
                3,
                json!({"state": "retry", "attempt": 1}),
            ),
            ev(
                "assistant.message.start",
                4,
                json!({"messageId": "a2", "role": "assistant", "startedAt": 2000}),
            ),
            ev(
                "assistant.message.end",
                5,
                json!({"messageId": "a2", "text": "p", "error": fail}),
            ),
            ev("session.error", 6, fail.clone()),
        ],
    );
    assert!(msg(&s, "a1").error.is_some());
    assert_eq!(
        msg(&s, "a2")
            .error
            .as_ref()
            .and_then(|e| e.message.as_deref()),
        Some("overloaded")
    );
}
