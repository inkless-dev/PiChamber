//! Ports of `message/partUtils.test.ts`, `lib/messagePreview.test.ts` and the
//! label logic of `components/TurnWorkingHeader.test.tsx`.

mod common;

use std::collections::HashSet;

use common::*;
use pc_protocol::ToolState;
use pc_timeline::activity::ActivitySummary;
use pc_timeline::entry::{EntryPart, FileInfo};
use pc_timeline::messages::{
    final_parts, format_turn_duration, full_text, has_renderable_content, is_renderable,
    message_preview, resolve_turn_duration,
};
use pc_timeline::rows::HeaderStatus;
use serde_json::json;

// partUtils

#[test]
fn retains_every_terminal_tool_regardless_of_count_or_terminal_timestamp() {
    let tools: Vec<_> = (0..9)
        .map(|i| {
            let state = if i % 2 == 0 {
                ToolState::Completed
            } else {
                ToolState::Error
            };
            tool("read", json!({"path": format!("/tmp/file-{i}.txt")}), state)
        })
        .collect();
    let ids: Vec<String> = (0..9).map(|i| format!("tool-{i}")).collect();
    let parts: Vec<EntryPart<'_>> = tools
        .iter()
        .zip(&ids)
        .enumerate()
        .map(|(i, (t, id))| EntryPart::tool(id, i as u32, t))
        .collect();
    assert!(parts.iter().all(is_renderable));
}

#[test]
fn keeps_final_text_and_files_while_moving_progress_parts_to_the_rail() {
    let read = tool("read", json!({}), ToolState::Completed);
    let parts = [
        EntryPart::text("progress", 0, "checking first"),
        EntryPart::tool("tool-1", 1, &read),
        EntryPart::reasoning("reasoning-1", 2, "thinking"),
        EntryPart::text("answer", 3, "done"),
        EntryPart::file(
            "file-1",
            4,
            FileInfo {
                filename: Some("result.txt"),
                ..Default::default()
            },
        ),
    ];
    let rail: HashSet<&str> = ["progress", "tool-1", "reasoning-1"].into();
    let kept: Vec<&str> = final_parts(parts.iter().copied(), |p| {
        rail.contains(p.key("m1").as_str())
    })
    .map(|p| p.id.unwrap())
    .collect();
    assert_eq!(kept, ["answer", "file-1"]);
}

/// The `compaction` part case is not ported: Pi has no compaction parts.
#[test]
fn hides_the_empty_assistant_message_start_echo() {
    assert!(!has_renderable_content(std::iter::empty(), None));
    assert!(!has_renderable_content(
        [EntryPart::text("t1", 0, "")].into_iter(),
        None
    ));
    assert!(!has_renderable_content(
        [EntryPart::text("t2", 0, "   ")].into_iter(),
        None
    ));
}

#[test]
fn keeps_messages_with_text_tools_reasoning_files_or_errors() {
    let read = tool("read", json!({}), ToolState::Completed);
    assert!(has_renderable_content(
        [EntryPart::text("t3", 0, "hi")].into_iter(),
        None
    ));
    assert!(has_renderable_content(
        [EntryPart::tool("tool-1", 0, &read)].into_iter(),
        None
    ));
    assert!(has_renderable_content(
        [EntryPart::reasoning("r1", 0, "...")].into_iter(),
        None
    ));
    let image = FileInfo {
        mime: Some("image/png"),
        url: Some("blob:x"),
        ..Default::default()
    };
    assert!(has_renderable_content(
        [EntryPart::file("f1", 0, image)].into_iter(),
        None
    ));
    assert!(has_renderable_content(
        std::iter::empty(),
        Some("Something failed")
    ));
    assert!(has_renderable_content(
        [EntryPart::text("t4", 0, "")].into_iter(),
        Some("Failed")
    ));
}

// messagePreview

#[test]
fn joins_text_parts_for_full_text() {
    let parts = [
        EntryPart::text("a", 0, "hello"),
        EntryPart::text("b", 1, "world"),
    ];
    assert_eq!(full_text(parts.into_iter()), "hello\nworld");
}

#[test]
fn collapses_newlines_and_truncates_previews() {
    assert_eq!(
        message_preview(
            [EntryPart::text("a", 0, "line one\nline two")].into_iter(),
            80
        ),
        "line one line two"
    );
    assert_eq!(
        message_preview(
            [EntryPart::text("a", 0, "abcdefghijklmnopqrstuvwxyz")].into_iter(),
            10
        ),
        "abcdefghij…"
    );
}

#[test]
fn returns_empty_string_when_there_is_no_text() {
    assert_eq!(message_preview(std::iter::empty(), 80), "");
    let file = [EntryPart::file("f", 0, FileInfo::default())];
    assert_eq!(full_text(file.into_iter()), "");
}

// TurnWorkingHeader labels

fn settled(duration_ms: Option<f64>, steered: bool) -> HeaderStatus {
    HeaderStatus::Settled {
        duration_ms,
        steered,
        clauses: Vec::new(),
        failed: 0,
    }
}

#[test]
fn keeps_a_completed_turn_visible_with_its_duration() {
    let d = resolve_turn_duration(Some(1_000.0), Some(3_500.0), None);
    assert_eq!(
        settled(d, false).label(false).as_deref(),
        Some("Worked for 2.5s")
    );
}

#[test]
fn marks_a_turn_that_was_ended_by_steering() {
    assert_eq!(
        settled(Some(15_800.0), true).label(false).as_deref(),
        Some("Worked for 15.8s · Steered")
    );
}

#[test]
fn does_not_invent_a_settled_duration_before_completion() {
    let d = resolve_turn_duration(Some(1_000.0), None, None);
    assert_eq!(d, None);
    assert_eq!(settled(d, false).label(false), None);
}

#[test]
fn keeps_a_reopen_control_beside_a_settled_collapsed_turn() {
    assert_eq!(
        settled(Some(14_000.0), false).label(true).as_deref(),
        Some("Worked for 14.0s")
    );
}

#[test]
fn a_latest_turn_last_seen_working_while_reconnecting_is_labelled() {
    assert_eq!(
        HeaderStatus::Reconnecting.label(true).as_deref(),
        Some("Reconnecting · last seen working")
    );
}

#[test]
fn a_settled_turn_with_activity_but_no_duration_gets_a_neutral_label() {
    assert_eq!(
        settled(None, false).label(true).as_deref(),
        Some("Agent activity")
    );
}

#[test]
fn a_settled_turn_says_what_its_tools_did_with_failures_marked() {
    let summary = ActivitySummary {
        files_read: 1,
        files_edited: 1,
        commands: 2,
        failed: 1,
        ..Default::default()
    };
    let status = HeaderStatus::Settled {
        duration_ms: Some(48_000.0),
        steered: false,
        clauses: pc_timeline::activity::activity_clauses(&summary),
        failed: summary.failed,
    };
    assert_eq!(status.label(true).as_deref(), Some("Worked for 48.0s"));
    assert_eq!(
        status.summary_text(),
        " · 1 file read · 1 file edited · 2 commands"
    );
    assert_eq!(status.failure_text().as_deref(), Some(" · 1 error"));
}

#[test]
fn a_reconnecting_turn_shows_no_counts() {
    assert_eq!(HeaderStatus::Reconnecting.summary_text(), "");
    assert_eq!(HeaderStatus::Reconnecting.failure_text(), None);
}

#[test]
fn formats_long_durations_in_minutes() {
    assert_eq!(format_turn_duration(65_000.0), "1m 5s");
    assert_eq!(format_turn_duration(0.0), "0.1s");
}
