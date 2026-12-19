//! Ports of `lib/turns/projectTurnActivity.test.ts` and
//! `lib/turns/summarizeTurnActivity.test.ts`.

mod common;

use common::*;
use pc_protocol::ToolState;
use pc_sync::ToolCall;
use pc_timeline::activity::{
    ActivityInput, ActivityKind, ActivityProjection, activity_clauses, activity_failures,
    project_activity, project_summary, summarize,
};
use pc_timeline::entry::{Entry, EntryPart};
use serde_json::{Value, json};

fn activity(assistants: &[Entry<'_>], reveal_all: bool) -> ActivityProjection {
    let refs: Vec<&Entry<'_>> = assistants.iter().collect();
    let summary = project_summary(&refs);
    project_activity(
        &refs,
        ActivityInput {
            turn_id: "turn-1",
            summary: summary.as_ref(),
            show_justification: true,
            reveal_all,
            directory: "/work",
        },
    )
}

fn ids(p: &ActivityProjection) -> Vec<&str> {
    p.parts.iter().map(|a| a.id.as_str()).collect()
}

fn revealed(p: &ActivityProjection) -> Vec<&str> {
    let mut ids: Vec<&str> = p.revealed.iter().map(String::as_str).collect();
    ids.sort();
    ids
}

fn completed(name: &str) -> ToolCall {
    tool(name, json!({}), ToolState::Completed)
}

#[test]
fn classifies_earlier_text_as_progress_when_a_later_activity_and_answer_exist() {
    let read = completed("read");
    let p1 = [EntryPart::text(
        "progress",
        0,
        "I will inspect the project first.",
    )];
    let p2 = [EntryPart::tool("tool-1", 0, &read)];
    let p3 = [EntryPart::text("answer", 0, "The project is ready.")];
    let assistants = [
        with_parts(assistant("assistant-1", "u", 1.0), &p1),
        with_parts(assistant("assistant-2", "u", 2.0), &p2),
        done(with_parts(assistant("assistant-3", "u", 3.0), &p3), 3.0),
    ];
    let p = activity(&assistants, false);
    assert_eq!(ids(&p), ["progress", "tool-1"]);
    assert_eq!(p.parts[0].kind, ActivityKind::Justification);
    assert_eq!(p.parts[1].kind, ActivityKind::Tool);
}

#[test]
fn shows_every_mid_turn_response_in_the_body_too_when_the_toggle_is_on() {
    let task = completed("task");
    let p1 = [EntryPart::text("progress-1", 0, "First I will look.")];
    let p2 = [
        EntryPart::tool("task-1", 0, &task),
        EntryPart::text("progress-2", 1, "Then I will edit."),
    ];
    let p3 = [EntryPart::text("answer", 0, "Done.")];
    let assistants = [
        with_parts(assistant("assistant-1", "u", 1.0), &p1),
        with_parts(assistant("assistant-2", "u", 2.0), &p2),
        done(with_parts(assistant("assistant-3", "u", 3.0), &p3), 3.0),
    ];
    let on = activity(&assistants, true);
    assert_eq!(ids(&on), ["progress-1", "task-1", "progress-2"]);
    let progress_2 = on.parts.iter().position(|a| a.id == "progress-2").unwrap();
    assert!(on.segments.iter().any(|s| s.parts.contains(&progress_2)));
    assert_eq!(revealed(&on), ["progress-1", "progress-2"]);

    let off = activity(&assistants, false);
    assert_eq!(ids(&off), ["progress-1", "task-1", "progress-2"]);
    assert!(off.revealed.is_empty());
}

#[test]
fn keeps_compaction_summaries_in_the_rail_only_when_the_toggle_is_on() {
    let read = completed("read");
    let c = [EntryPart::text(
        "compaction-text",
        0,
        "Earlier work, summarized.",
    )];
    let p2 = [
        EntryPart::tool("tool-1", 0, &read),
        EntryPart::text("progress", 1, "Reading the file."),
    ];
    let p3 = [EntryPart::text("answer", 0, "Done.")];
    let mut compaction = with_parts(assistant("compaction", "u", 1.0), &c);
    compaction.compaction_summary = true;
    let assistants = [
        compaction,
        with_parts(assistant("assistant-2", "u", 2.0), &p2),
        done(with_parts(assistant("assistant-3", "u", 3.0), &p3), 3.0),
    ];
    let p = activity(&assistants, true);
    assert!(ids(&p).contains(&"compaction-text"));
    assert_eq!(revealed(&p), ["progress"]);
}

#[test]
fn keeps_the_confirmed_summary_out_of_progress_activity() {
    let read = completed("read");
    let parts = [
        EntryPart::text("intro", 0, "First I will check the file."),
        EntryPart::tool("tool-1", 1, &read),
        EntryPart::text("answer", 2, "Here is the result."),
    ];
    let assistants = [done(
        with_parts(assistant("assistant-1", "u", 1.0), &parts),
        1.0,
    )];
    assert_eq!(ids(&activity(&assistants, false)), ["intro", "tool-1"]);
}

// summarizeTurnActivity

fn call(name: &str, input: Value) -> ToolCall {
    tool(name, input, ToolState::Completed)
}

#[test]
fn counts_each_file_once_however_often_it_was_read_or_edited() {
    let tools = [
        call("read", json!({"path": "src/a.ts"})),
        call("read", json!({"path": "src/a.ts"})),
        call("read", json!({"path": "src/b.ts"})),
        call("edit", json!({"path": "src/a.ts"})),
        call("edit", json!({"path": "src/a.ts"})),
        call("write", json!({"path": "src/c.ts"})),
    ];
    let s = summarize(&tools);
    assert_eq!(s.files_read, 2);
    assert_eq!(s.files_edited, 2);
    assert_eq!(activity_clauses(&s), ["2 files read", "2 files edited"]);
}

#[test]
fn counts_the_children_a_subagent_call_starts_not_its_guide_list_or_failed_calls() {
    let tools = [
        call(
            "subagent",
            json!({"action": "guide", "options": {"topic": "workflows"}}),
        ),
        call("subagent", json!({"action": "list"})),
        tool(
            "subagent",
            json!({"cwd": "/repo", "workflow": true}),
            ToolState::Error,
        ),
        call(
            "subagent",
            json!({"agent": "scout", "task": "Map the repo"}),
        ),
        call(
            "subagent",
            json!({"tasks": [{"agent": "a", "task": "x"}, {"agent": "b", "task": "y"}]}),
        ),
    ];
    let s = summarize(&tools);
    assert_eq!(s.subagents, 3);
    assert_eq!(s.other_tools, 3);
    assert_eq!(s.failed, 1);
    assert_eq!(activity_clauses(&s), ["3 sub-agents", "3 other tools"]);
}

#[test]
fn names_commands_searches_fetches_sub_agents_and_other_tools_in_reading_order() {
    let tools = [
        call("bash", json!({"command": "bun test"})),
        call("grep", json!({"pattern": "charge"})),
        call("find", json!({})),
        call("webfetch", json!({})),
        call("task", json!({})),
        call("todowrite", json!({})),
        call("read", json!({"path": "README.md"})),
    ];
    assert_eq!(
        activity_clauses(&summarize(&tools)),
        [
            "1 file read",
            "2 searches",
            "1 page fetched",
            "1 command",
            "1 sub-agent",
            "1 other tool"
        ]
    );
}

/// Adapted: Pi tool states have no `failed`; `mapPart` reads an unknown
/// state as completed, so only the `error` call counts here (TS: 2).
#[test]
fn counts_failed_calls_whatever_their_kind() {
    let tools = [
        tool("bash", json!({}), ToolState::Error),
        tool("edit", json!({"path": "a.ts"}), ToolState::Error),
        tool("read", json!({"path": "a.ts"}), ToolState::Completed),
        tool("bash", json!({}), ToolState::Running),
        tool(
            "edit",
            json!({"path": "b.ts"}),
            ToolState::Other("failed".into()),
        ),
    ];
    let s = summarize(&tools);
    assert_eq!(s.failed, 2);
    assert_eq!(activity_failures(s.failed), "2 errors");
    assert_eq!(activity_failures(1), "1 error");
    assert_eq!(s.commands, 2);
}

#[test]
fn a_call_without_a_path_still_counts() {
    let tools = [
        call("read", json!({})),
        call("read", json!({})),
        call("edit", json!({})),
    ];
    let s = summarize(&tools);
    assert_eq!(s.files_read, 2);
    assert_eq!(s.files_edited, 1);
}

#[test]
fn says_tools_rather_than_other_tools_when_nothing_else_was_named() {
    let tools = [call("mcp_lookup", json!({})), call("question", json!({}))];
    assert_eq!(activity_clauses(&summarize(&tools)), ["2 tools"]);
}

#[test]
fn has_no_clauses_for_a_turn_that_only_reasoned() {
    assert!(activity_clauses(&summarize(&[])).is_empty());
}
