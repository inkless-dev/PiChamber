//! A turn's activity rail and final answer: `projectTurnActivity.ts`,
//! `projectTurnSummary.ts`, `summarizeTurnActivity.ts`, `constants.ts`.

use std::collections::{HashMap, HashSet};

use pc_sync::{Ms, ToolCall};
use serde_json::Value;

use crate::entry::{Entry, EntryPart, EntryPartKind, PartRef};
use crate::tools::{
    ToolStatus, ToolView, normalize_tool_name, obj, primary_tool_path, str_field,
    subagent_launch_count, tool_view,
};

/// `ACTIVITY_STANDALONE_TOOL_NAMES`: tools that open their own segment.
pub const STANDALONE_TOOLS: &[&str] = &["task"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Tool,
    Reasoning,
    /// Progress text between tool calls (`justification`).
    Justification,
}

/// `TurnActivityRecord`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRecord {
    /// Part key (`part.id`, or `${messageId}:thinking|text`).
    pub id: String,
    pub message_id: String,
    pub part: PartRef,
    /// Position among the message's display parts.
    pub part_index: usize,
    pub kind: ActivityKind,
    /// Tool end time (`state.time.end`).
    pub ended_at: Option<Ms>,
    /// Row model for tool activity.
    pub tool: Option<Box<ToolView>>,
}

/// `TurnActivityGroup`: rail segments split by standalone tools.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityGroup {
    pub id: String,
    pub anchor_message_id: String,
    pub after_tool_part_id: Option<String>,
    /// Indexes into the turn's activity list.
    pub parts: Vec<usize>,
}

/// `TurnSummaryRecord` with a source.
#[derive(Debug, Clone, PartialEq)]
pub struct SummarySource {
    pub message_id: String,
    pub part_id: String,
    pub part: PartRef,
    /// Index of the message among the turn's assistants.
    pub message_position: usize,
    pub part_index: usize,
}

fn part_ref(message: &Entry<'_>, part: &EntryPart<'_>) -> PartRef {
    PartRef {
        message_id: message.id.to_string(),
        slot: part.slot,
    }
}

fn find_latest_text(assistants: &[&Entry<'_>], require_stop: bool) -> Option<SummarySource> {
    for (position, message) in assistants.iter().enumerate().rev() {
        if message.compaction_summary {
            continue;
        }
        if require_stop && message.finish != Some(crate::entry::Finish::Stop) {
            continue;
        }
        let parts: Vec<EntryPart<'_>> = message.parts().collect();
        for (index, part) in parts.iter().enumerate().rev() {
            if part.kind != EntryPartKind::Text || part.meaningful_text().is_none() {
                continue;
            }
            return Some(SummarySource {
                message_id: message.id.to_string(),
                part_id: part.key(&message.id),
                part: part_ref(message, part),
                message_position: position,
                part_index: index,
            });
        }
    }
    None
}

/// `projectTurnSummary`: the newest non-empty text of a stopped message,
/// else of any message.
pub fn project_summary(assistants: &[&Entry<'_>]) -> Option<SummarySource> {
    find_latest_text(assistants, true).or_else(|| find_latest_text(assistants, false))
}

/// Output of [`project_activity`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityProjection {
    pub parts: Vec<ActivityRecord>,
    pub segments: Vec<ActivityGroup>,
    /// Justification part ids the body also shows (Show all agent responses).
    pub revealed: HashSet<String>,
    pub has_tools: bool,
    pub has_reasoning: bool,
}

/// Inputs of [`project_activity`].
#[derive(Debug, Clone, Copy)]
pub struct ActivityInput<'s> {
    pub turn_id: &'s str,
    pub summary: Option<&'s SummarySource>,
    /// `showTextJustificationActivity` (always on in the chat).
    pub show_justification: bool,
    /// `revealAllJustification` (Show all agent responses).
    pub reveal_all: bool,
    /// Directory for relative tool paths.
    pub directory: &'s str,
}

/// `projectTurnActivity`.
pub fn project_activity(assistants: &[&Entry<'_>], input: ActivityInput<'_>) -> ActivityProjection {
    let mut out = ActivityProjection::default();
    let mut turn_has_non_text = false;
    for message in assistants {
        for part in message.parts() {
            match part.kind {
                EntryPartKind::Tool => {
                    out.has_tools = true;
                    turn_has_non_text = true;
                }
                EntryPartKind::Reasoning => {
                    turn_has_non_text = true;
                    out.has_reasoning |= part.meaningful_text().is_some();
                }
                _ => {}
            }
        }
    }
    let summary_message = input.summary.map(|s| s.message_position);
    let mut task_message: HashMap<String, String> = HashMap::new();
    let mut task_order: Vec<String> = Vec::new();
    let mut by_after_tool: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    let mut current_after: Option<String> = None;

    for (message_index, message) in assistants.iter().enumerate() {
        let parts: Vec<EntryPart<'_>> = message.parts().collect();
        let message_has_tool = parts.iter().any(|p| p.kind == EntryPartKind::Tool);
        let finish = message.finish;
        for (part_index, part) in parts.iter().enumerate() {
            let is_tool = part.kind == EntryPartKind::Tool;
            let text = matches!(part.kind, EntryPartKind::Text | EntryPartKind::Reasoning)
                .then(|| part.meaningful_text())
                .flatten();
            let part_id = part.key(&message.id);
            let standalone = is_tool
                && part
                    .tool
                    .is_some_and(|t| STANDALONE_TOOLS.contains(&t.name.to_lowercase().as_str()));
            if standalone {
                if !task_message.contains_key(&part_id) {
                    task_message.insert(part_id.clone(), message.id.to_string());
                    task_order.push(part_id.clone());
                }
                current_after = Some(part_id.clone());
            }
            let is_summary_part = input
                .summary
                .is_some_and(|s| s.message_id == *message.id && s.part_id == part_id);
            let is_confirmed_summary = part.kind == EntryPartKind::Text
                && text.is_some()
                && finish != Some(crate::entry::Finish::Error)
                && is_summary_part;
            let is_before_summary = summary_message.is_some_and(|sm| {
                message_index < sm
                    || (message_index == sm
                        && input.summary.is_some_and(|s| part_index < s.part_index))
            });
            let kind = if is_tool {
                Some(ActivityKind::Tool)
            } else if part.kind == EntryPartKind::Reasoning {
                text.map(|_| ActivityKind::Reasoning)
            } else if input.show_justification
                && part.kind == EntryPartKind::Text
                && text.is_some()
                && (message.compaction_summary
                    || (!is_confirmed_summary
                        && (message_has_tool
                            || finish == Some(crate::entry::Finish::Error)
                            || turn_has_non_text
                            || is_before_summary)))
            {
                Some(ActivityKind::Justification)
            } else {
                None
            };
            let Some(kind) = kind else { continue };
            let tool = part.tool;
            let record = ActivityRecord {
                id: part_id.clone(),
                message_id: message.id.to_string(),
                part: part_ref(message, part),
                part_index,
                kind,
                ended_at: tool.and_then(|t| t.ended_at),
                tool: tool.map(|t| Box::new(tool_view(t, input.directory))),
            };
            if kind == ActivityKind::Justification
                && input.reveal_all
                && !message.compaction_summary
            {
                out.revealed.insert(part_id.clone());
            }
            out.parts.push(record);
            if kind == ActivityKind::Tool && standalone {
                continue;
            }
            by_after_tool
                .entry(current_after.clone())
                .or_default()
                .push(out.parts.len() - 1);
        }
    }

    let keys = std::iter::once(None).chain(task_order.iter().cloned().map(Some));
    for after in keys {
        let Some(indices) = by_after_tool.remove(&after) else {
            continue;
        };
        let anchor = match &after {
            None => assistants
                .iter()
                .find(|m| indices.iter().any(|&i| out.parts[i].message_id == *m.id))
                .map(|m| m.id.to_string()),
            Some(id) => task_message.get(id).cloned(),
        };
        let Some(anchor) = anchor else { continue };
        out.segments.push(ActivityGroup {
            id: format!(
                "{}:{}:{}",
                input.turn_id,
                anchor,
                after.as_deref().unwrap_or("start")
            ),
            anchor_message_id: anchor,
            after_tool_part_id: after,
            parts: indices,
        });
    }
    out
}

/// What a settled turn's tools did (`TurnActivitySummary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActivitySummary {
    pub files_read: u32,
    pub files_edited: u32,
    pub commands: u32,
    pub searches: u32,
    pub fetches: u32,
    pub subagents: u32,
    pub other_tools: u32,
    pub failed: u32,
}

const READ_TOOLS: &[&str] = &["read", "view", "file_read", "cat"];
const EDIT_TOOLS: &[&str] = &[
    "edit",
    "multiedit",
    "apply_patch",
    "str_replace",
    "str_replace_based_edit_tool",
    "write",
    "create",
    "file_write",
];
const COMMAND_TOOLS: &[&str] = &["bash", "shell", "cmd", "terminal"];
const SEARCH_TOOLS: &[&str] = &[
    "grep",
    "find",
    "glob",
    "ls",
    "list",
    "list_files",
    "search",
    "ripgrep",
    "codesearch",
    "websearch",
    "web-search",
    "search_web",
];
const FETCH_TOOLS: &[&str] = &["fetch", "webfetch", "curl", "wget"];

fn read_path(input: Option<&Value>) -> Option<String> {
    let input = obj(input);
    ["path", "filePath", "file_path"].iter().find_map(|k| {
        str_field(input, k)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

/// `summarizeTurnActivity` over the turn's tool calls. A failed call is one
/// whose mapped status is `error` (Pi has no `failed`/`timeout` states).
pub fn summarize<'a>(tools: impl IntoIterator<Item = &'a ToolCall>) -> ActivitySummary {
    let mut summary = ActivitySummary::default();
    let mut read = HashSet::new();
    let mut edited = HashSet::new();
    let (mut unnamed_reads, mut unnamed_edits) = (0, 0);
    for tool in tools {
        let name = normalize_tool_name(&tool.name);
        let failed = ToolStatus::of(&tool.state) == ToolStatus::Error;
        summary.failed += u32::from(failed);
        let input = tool.input.as_ref();
        let name = name.as_str();
        if READ_TOOLS.contains(&name) {
            match read_path(input) {
                Some(p) => {
                    read.insert(p);
                }
                None => unnamed_reads += 1,
            }
        } else if EDIT_TOOLS.contains(&name) {
            match primary_tool_path(name, input, tool.metadata.as_ref())
                .or_else(|| read_path(input))
            {
                Some(p) => {
                    edited.insert(p);
                }
                None => unnamed_edits += 1,
            }
        } else if COMMAND_TOOLS.contains(&name) {
            summary.commands += 1;
        } else if SEARCH_TOOLS.contains(&name) {
            summary.searches += 1;
        } else if FETCH_TOOLS.contains(&name) {
            summary.fetches += 1;
        } else if name == "task" {
            summary.subagents += 1;
        } else if name == "subagent" {
            let started = if failed {
                0
            } else {
                subagent_launch_count(input)
            };
            if started > 0 {
                summary.subagents += started;
            } else {
                summary.other_tools += 1;
            }
        } else {
            summary.other_tools += 1;
        }
    }
    summary.files_read = read.len() as u32 + unnamed_reads;
    summary.files_edited = edited.len() as u32 + unnamed_edits;
    summary
}

fn count(n: u32, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// `formatTurnActivityClauses`: count-first clauses in reading order.
pub fn activity_clauses(s: &ActivitySummary) -> Vec<String> {
    let mut clauses = Vec::new();
    if s.files_read > 0 {
        clauses.push(format!("{} read", count(s.files_read, "file", "files")));
    }
    if s.searches > 0 {
        clauses.push(count(s.searches, "search", "searches"));
    }
    if s.fetches > 0 {
        clauses.push(format!("{} fetched", count(s.fetches, "page", "pages")));
    }
    if s.files_edited > 0 {
        clauses.push(format!("{} edited", count(s.files_edited, "file", "files")));
    }
    if s.commands > 0 {
        clauses.push(count(s.commands, "command", "commands"));
    }
    if s.subagents > 0 {
        clauses.push(count(s.subagents, "sub-agent", "sub-agents"));
    }
    if s.other_tools > 0 {
        let named = !clauses.is_empty();
        clauses.push(if named {
            count(s.other_tools, "other tool", "other tools")
        } else {
            count(s.other_tools, "tool", "tools")
        });
    }
    clauses
}

/// `formatTurnActivityFailures`: `1 error`, `2 errors`.
pub fn activity_failures(failed: u32) -> String {
    count(failed, "error", "errors")
}
