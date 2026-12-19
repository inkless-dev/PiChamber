//! Row text helpers: tool rows (`toolDisplay.ts`, `ToolPart` descriptions),
//! live shell rows (`BashExecutionRow.tsx`) and timestamps
//! (`formatTimestampForDisplay`).

mod common;

use common::*;
use pc_protocol::ToolState;
use pc_protocol::model::BashExecution;
use pc_timeline::bash::{BashNote, BashRow, BashStatus};
use pc_timeline::time_format::{TimeFormat, format_time, format_timestamp};
use pc_timeline::tools::{
    ToolDescription, ToolStatus, format_tool_duration, to_fixed_1, tool_view,
};
use serde_json::json;

#[test]
fn tool_rows_name_the_tool_and_show_a_relative_path() {
    let edit = tool(
        "edit",
        json!({"path": "/work/src/a.ts"}),
        ToolState::Completed,
    );
    let view = tool_view(&edit, "/work");
    assert_eq!(view.display_name, "Edit file");
    assert_eq!(
        view.description,
        Some(ToolDescription::Path("src/a.ts".into()))
    );
    assert_eq!(view.status, ToolStatus::Completed);

    // Shell rows never show `input.description`; other tools do.
    let bash = tool(
        "bash",
        json!({"command": "ls -la", "description": "List files"}),
        ToolState::Error,
    );
    let view = tool_view(&bash, "/work");
    assert_eq!(view.display_name, "Shell command");
    assert_eq!(view.justification, None);
    assert!(view.is_error());
    let grep = tool(
        "grep",
        json!({"pattern": "x", "description": "Find callers"}),
        ToolState::Completed,
    );
    assert_eq!(
        tool_view(&grep, "/work").justification.as_deref(),
        Some("Find callers")
    );
}

#[test]
fn durations_round_like_to_fixed() {
    assert_eq!(to_fixed_1(0.25), "0.3");
    assert_eq!(to_fixed_1(2.738), "2.7");
    assert_eq!(format_tool_duration(1_000.0, Some(3_500.0), 0.0), "2.5s");
}

fn execution(phase: &str, extra: serde_json::Value) -> BashExecution {
    let mut raw = json!({"id": "b1", "command": "make", "phase": phase, "startedAt": 5});
    for (k, v) in extra.as_object().unwrap() {
        raw[k] = v.clone();
    }
    serde_json::from_value(raw).expect("execution")
}

#[test]
fn live_shell_rows_show_running_failed_and_pending_states() {
    let running = BashRow::live(&execution("running", json!({})));
    assert_eq!(running.status, Some(BashStatus::Running));
    assert!(running.running);
    assert_eq!(running.note, None);

    let failed = BashRow::live(&execution("failed", json!({"error": "spawn failed"})));
    assert_eq!(
        failed.status.as_ref().map(BashStatus::text).as_deref(),
        Some("Failed")
    );
    assert_eq!(failed.note, Some(BashNote::Failed("spawn failed".into())));

    let done = BashRow::live(&execution(
        "completed",
        json!({"exitCode": 0, "truncated": true}),
    ));
    assert_eq!(done.status, None);
    assert_eq!(
        done.note.as_ref().map(BashNote::text),
        Some("Added to the conversation when the current response ends.")
    );
    assert_eq!(done.marks(), ["Output truncated"]);
}

/// 2026-03-04 14:05 UTC.
const AT: f64 = 1_772_633_100_000.0;
const DAY: f64 = 86_400_000.0;

#[test]
fn timestamps_read_as_time_yesterday_date_or_date_with_year() {
    assert_eq!(format_time(AT, 0, TimeFormat::Auto), "2:05 PM");
    assert_eq!(format_time(AT, 0, TimeFormat::H24), "14:05");
    assert_eq!(format_time(AT, -300, TimeFormat::Auto), "9:05 AM");
    assert_eq!(
        format_timestamp(AT, AT + 60_000.0, 0, TimeFormat::Auto),
        "2:05 PM"
    );
    assert_eq!(
        format_timestamp(AT, AT + DAY, 0, TimeFormat::Auto),
        "Yesterday 2:05 PM"
    );
    assert_eq!(
        format_timestamp(AT, AT + 5.0 * DAY, 0, TimeFormat::Auto),
        "Mar 4, 2:05 PM"
    );
    assert_eq!(
        format_timestamp(AT, AT + 365.0 * DAY, 0, TimeFormat::H24),
        "Mar 4, 2026, 14:05"
    );
}
