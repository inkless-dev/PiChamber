//! Flat rows for a virtualized list: what `MessageList` → `TurnBlock` →
//! `TurnItem` (user slot, `TurnWorkingHeader`, `TurnActivityRail`,
//! `TurnAssistantBlock`) and `UngroupedMessageRow` mount, in order.
//!
//! Rows depend on view state (rail open/closed, windowing, folded history),
//! which the caller keeps per turn id in [`ViewStates`].

use std::collections::HashMap;

use pc_sync::{Delivery, Ms};

use crate::activity::{ActivityKind, activity_clauses, activity_failures};
use crate::body::{BodyPart, FooterFacts};
use crate::disclosure::{
    ASSISTANT_MESSAGE_REVEAL_BATCH, INITIAL_ASSISTANT_MESSAGE_COUNT, INITIAL_VISIBLE_TOOL_COUNT,
    RailFacts, TurnDisclosure, should_fold_history_turn, visible_activity,
};
use crate::messages::{ErrorBanner, format_turn_duration, resolve_turn_duration};
use crate::notices::{NoticeAnchor, partition_notices, split_notices};
use crate::timeline::{Block, ExtensionWorkingState, Timeline, TurnLive, Ungrouped};
use crate::tools::ToolView;
use crate::turns::{StreamPhase, TurnNotice, TurnRecord};
use crate::working::is_turn_assistant_working;

/// Live status line of the working turn (`LiveTurnStatus`).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveStatus {
    /// `Steering agent`, or the extension's working message; `None` uses the
    /// app's generic status.
    pub text: Option<String>,
    /// The extension hid the indicator.
    pub hidden: bool,
    pub started_at: Option<Ms>,
}

/// Header state (`TurnWorkingHeader`).
#[derive(Debug, Clone, PartialEq)]
pub enum HeaderStatus {
    Live(LiveStatus),
    /// `Reconnecting · last seen working`.
    Reconnecting,
    Settled {
        duration_ms: Option<Ms>,
        steered: bool,
        /// `1 file read`, `2 commands`, ...
        clauses: Vec<String>,
        failed: u32,
    },
}

impl HeaderStatus {
    /// The label text (`statusLabel`), or `None` for an empty header.
    pub fn label(&self, has_activity: bool) -> Option<String> {
        match self {
            Self::Live(_) => Some("Agent working".to_owned()),
            Self::Reconnecting => Some("Reconnecting · last seen working".to_owned()),
            Self::Settled {
                duration_ms: Some(d),
                steered,
                ..
            } => Some(format!(
                "Worked for {}{}",
                format_turn_duration(*d),
                if *steered { " · Steered" } else { "" }
            )),
            Self::Settled { .. } if has_activity => Some("Agent activity".to_owned()),
            Self::Settled { .. } => None,
        }
    }

    /// ` · 1 file read · 2 commands` after the label.
    pub fn summary_text(&self) -> String {
        match self {
            Self::Settled { clauses, .. } => clauses.iter().map(|c| format!(" · {c}")).collect(),
            _ => String::new(),
        }
    }

    /// ` · 1 error` in the error colour.
    pub fn failure_text(&self) -> Option<String> {
        match self {
            Self::Settled { failed, .. } if *failed > 0 => {
                Some(format!(" · {}", activity_failures(*failed)))
            }
            _ => None,
        }
    }
}

/// Rail toggle on the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailToggle {
    None,
    Closed,
    Open,
}

/// Whether a row's content still streams (`streamPhase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Streaming,
    Settled,
}

/// One rail row.
#[derive(Debug, Clone, PartialEq)]
pub enum RailItem {
    Tool {
        id: String,
        message_id: String,
        view: ToolView,
    },
    Reasoning {
        id: String,
        part: crate::entry::PartRef,
        liveness: Liveness,
    },
    Justification {
        id: String,
        part: crate::entry::PartRef,
        liveness: Liveness,
    },
    Notice(TurnNotice),
}

/// The footer under the last assistant of a settled turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Footer {
    pub facts: FooterFacts,
    pub timestamp: Option<Ms>,
}

/// One assistant message with final content.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantRow {
    pub message_id: String,
    pub parts: Vec<BodyPart>,
    pub error: Option<ErrorBanner>,
    /// `isWorking`: the footer waits.
    pub working: bool,
    pub liveness: Liveness,
    pub footer: Option<Footer>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// Folded older turns (`FoldedHistoryGate`).
    HistoryGate {
        turn_ids: Vec<String>,
    },
    User {
        message_id: String,
        parts: Vec<BodyPart>,
        created_at: Option<Ms>,
        delivery: Delivery,
    },
    Header {
        status: HeaderStatus,
        toggle: RailToggle,
    },
    /// The activity rail; one row so its open/close animates as a unit.
    Rail {
        open: bool,
        /// `Load earlier activity` hides this many older tools.
        hidden_tools: usize,
        items: Vec<RailItem>,
    },
    Assistant(AssistantRow),
    /// `Load earlier response` (and `Load full response` when `load_all`).
    LoadEarlierResponse {
        hidden: usize,
        load_all: bool,
    },
    Notice(TurnNotice),
    Ungrouped(Ungrouped),
}

/// A list row with a stable key.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub key: String,
    pub turn_id: Option<String>,
    pub kind: RowKind,
}

/// Per-turn view state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnView {
    pub disclosure: TurnDisclosure,
    pub visible_tools: usize,
    pub revealed_assistants: usize,
}

/// View state for one session's timeline, keyed by turn id.
#[derive(Debug, Clone, Default)]
pub struct ViewStates {
    pub turns: HashMap<String, TurnView>,
    /// `revealedOlderCount` for history folding.
    pub revealed_older_turns: usize,
}

/// `RailFacts` of a turn under its live state.
pub fn rail_facts(turn: &TurnRecord, live: &TurnLive) -> RailFacts {
    RailFacts {
        activity_count: turn.activity.len(),
        has_final_text: turn.has_final_text(),
        live: live.live,
    }
}

impl ViewStates {
    /// Fold a new projection into the per-turn state (the `TurnItem`
    /// layout effect). Returns true when any rail opened or closed.
    pub fn observe(&mut self, timeline: &Timeline) -> bool {
        let mut changed = false;
        for (turn, live) in timeline.turns().iter().zip(&timeline.live) {
            let facts = rail_facts(turn, live);
            match self.turns.get_mut(&turn.turn_id) {
                Some(view) => changed |= view.disclosure.observe(facts),
                None => {
                    self.turns.insert(
                        turn.turn_id.clone(),
                        TurnView {
                            disclosure: TurnDisclosure::new(facts),
                            visible_tools: INITIAL_VISIBLE_TOOL_COUNT,
                            revealed_assistants: INITIAL_ASSISTANT_MESSAGE_COUNT,
                        },
                    );
                }
            }
        }
        changed
    }

    fn view(&self, turn: &TurnRecord, live: &TurnLive) -> TurnView {
        self.turns.get(&turn.turn_id).copied().unwrap_or(TurnView {
            disclosure: TurnDisclosure::new(rail_facts(turn, live)),
            visible_tools: INITIAL_VISIBLE_TOOL_COUNT,
            revealed_assistants: INITIAL_ASSISTANT_MESSAGE_COUNT,
        })
    }
}

fn turn_rows(timeline: &Timeline, index: usize, view: TurnView, rows: &mut Vec<Row>) {
    let turn = &timeline.turns()[index];
    let live = &timeline.live[index];
    let row = |key: String, kind: RowKind| Row {
        key,
        turn_id: Some(turn.turn_id.clone()),
        kind,
    };
    if !turn.user_body.is_empty() {
        rows.push(row(
            format!("msg:{}", turn.user_row_key),
            RowKind::User {
                message_id: turn.user_id.clone(),
                parts: turn.user_body.clone(),
                created_at: turn.user_created_at,
                delivery: turn.user_delivery,
            },
        ));
    }
    let has_activity = !turn.activity.is_empty();
    let open = has_activity && view.disclosure.is_expanded();
    let reconnecting = live.awaiting_recovery && !live.live;
    if !turn.assistants.is_empty() || live.live || reconnecting {
        let status = if live.live {
            HeaderStatus::Live(LiveStatus {
                text: match &timeline.extension_working {
                    ExtensionWorkingState::Message(m) => Some(m.clone()),
                    _ if turn.is_steering() => Some("Steering agent".to_owned()),
                    _ => None,
                },
                hidden: timeline.extension_working == ExtensionWorkingState::Hidden,
                started_at: turn.stream.started_at,
            })
        } else if reconnecting {
            HeaderStatus::Reconnecting
        } else {
            let summary = has_activity.then_some(turn.activity_summary);
            HeaderStatus::Settled {
                duration_ms: resolve_turn_duration(
                    turn.stream.started_at,
                    turn.stream.completed_at,
                    turn.stream.duration_ms,
                ),
                steered: turn.stream.phase == StreamPhase::Steered,
                clauses: summary.as_ref().map(activity_clauses).unwrap_or_default(),
                failed: summary.map_or(0, |s| s.failed),
            }
        };
        let toggle = match (has_activity, open) {
            (false, _) => RailToggle::None,
            (true, false) => RailToggle::Closed,
            (true, true) => RailToggle::Open,
        };
        rows.push(row(
            format!("turn:{}:header", turn.turn_id),
            RowKind::Header { status, toggle },
        ));
    }

    let notice_times: Vec<Option<Ms>> = turn.notices.iter().map(|n| Some(n.created_at)).collect();
    let created_by_id: HashMap<&str, Option<Ms>> = turn
        .assistants
        .iter()
        .map(|a| (a.id.as_str(), a.created_at))
        .collect();
    let final_answer_at = turn
        .has_final_text()
        .then(|| turn.summary.as_ref())
        .flatten()
        .and_then(|s| created_by_id.get(s.message_id.as_str()).copied().flatten());
    let partition = partition_notices(
        &notice_times,
        turn.activity
            .iter()
            .map(|a| created_by_id.get(a.message_id.as_str()).copied().flatten()),
        open,
        final_answer_at,
    );

    if has_activity {
        let (first, hidden_tools) = visible_activity(&turn.activity, view.visible_tools);
        let visible = &turn.activity[first..];
        let rail_times: Vec<Option<Ms>> = partition.rail.iter().map(|&i| notice_times[i]).collect();
        let anchors: Vec<NoticeAnchor<'_>> = visible
            .iter()
            .map(|a| NoticeAnchor {
                id: &a.id,
                created_at: created_by_id.get(a.message_id.as_str()).copied().flatten(),
            })
            .collect();
        let split = split_notices(&rail_times, &anchors);
        let notice = |i: usize| RailItem::Notice(turn.notices[partition.rail[i]].clone());
        let mut items = Vec::new();
        for activity in visible {
            for &i in split.before.get(&activity.id).into_iter().flatten() {
                items.push(notice(i));
            }
            let liveness = if live.live
                && timeline.active_streaming_id.as_deref() == Some(&activity.message_id)
            {
                Liveness::Streaming
            } else {
                Liveness::Settled
            };
            let item = match (activity.kind, activity.tool.as_deref()) {
                (ActivityKind::Tool, Some(view)) => RailItem::Tool {
                    id: activity.id.clone(),
                    message_id: activity.message_id.clone(),
                    view: view.clone(),
                },
                (ActivityKind::Tool, None) => continue,
                (ActivityKind::Reasoning, _) => RailItem::Reasoning {
                    id: activity.id.clone(),
                    part: activity.part.clone(),
                    liveness,
                },
                (ActivityKind::Justification, _) => RailItem::Justification {
                    id: activity.id.clone(),
                    part: activity.part.clone(),
                    liveness,
                },
            };
            items.push(item);
        }
        items.extend(split.trailing.iter().map(|&i| notice(i)));
        rows.push(row(
            format!("turn:{}:rail", turn.turn_id),
            RowKind::Rail {
                open,
                hidden_tools: if open { hidden_tools } else { 0 },
                items,
            },
        ));
    }

    assistant_rows(timeline, index, view, &partition.response, rows);
}

fn assistant_rows(
    timeline: &Timeline,
    index: usize,
    view: TurnView,
    response: &[usize],
    rows: &mut Vec<Row>,
) {
    let turn = &timeline.turns()[index];
    let live = &timeline.live[index];
    let is_last_turn = index + 1 == timeline.turns().len();
    let row = |key: String, kind: RowKind| Row {
        key,
        turn_id: Some(turn.turn_id.clone()),
        kind,
    };
    let Some(first) = turn.assistants.first() else {
        for &i in response {
            let n = &turn.notices[i];
            rows.push(row(n.id.clone(), RowKind::Notice(n.clone())));
        }
        return;
    };
    let tail: Vec<usize> = (1..turn.assistants.len())
        .filter(|&i| turn.assistants[i].body.has_content())
        .collect();
    let final_count = tail.len() + usize::from(first.body.has_content());
    let defer = !live.owns_active_stream && final_count > INITIAL_ASSISTANT_MESSAGE_COUNT;
    let visible_tail_count = if defer {
        view.revealed_assistants.saturating_sub(1)
    } else {
        tail.len()
    };
    let shown_tail = &tail[tail.len() - visible_tail_count.min(tail.len())..];
    let hidden = tail.len() - shown_tail.len();
    let shown: Vec<usize> = std::iter::once(0)
        .chain(shown_tail.iter().copied())
        .collect();
    let notice_times: Vec<Option<Ms>> = response
        .iter()
        .map(|&i| Some(turn.notices[i].created_at))
        .collect();
    let anchors: Vec<NoticeAnchor<'_>> = shown
        .iter()
        .map(|&i| NoticeAnchor {
            id: &turn.assistants[i].id,
            created_at: turn.assistants[i].created_at,
        })
        .collect();
    let split = split_notices(&notice_times, &anchors);
    let last_index = turn.assistants.len() - 1;
    for (position, &i) in shown.iter().enumerate() {
        if position == 1 && hidden > 0 {
            rows.push(row(
                format!("turn:{}:load-earlier", turn.turn_id),
                RowKind::LoadEarlierResponse {
                    hidden,
                    load_all: hidden > ASSISTANT_MESSAGE_REVEAL_BATCH,
                },
            ));
        }
        let a = &turn.assistants[i];
        for &n in split.before.get(&a.id).into_iter().flatten() {
            let notice = &turn.notices[response[n]];
            rows.push(row(notice.id.clone(), RowKind::Notice(notice.clone())));
        }
        if !a.body.has_content() {
            continue;
        }
        let working = is_turn_assistant_working(
            &a.id,
            timeline.active_streaming_id.as_deref(),
            a.body.retrying,
            is_last_turn && live.awaiting_recovery && i == last_index,
        );
        let footer = (i == last_index && a.body.has_text && !working).then(|| Footer {
            facts: a.body.footer.clone(),
            timestamp: a.body.timestamp(),
        });
        rows.push(row(
            format!("msg:{}", a.row_key),
            RowKind::Assistant(AssistantRow {
                message_id: a.id.clone(),
                parts: a.body.parts.clone(),
                error: a.body.error.clone(),
                working,
                liveness: if live.streaming_assistant.as_deref() == Some(&a.id) {
                    Liveness::Streaming
                } else {
                    Liveness::Settled
                },
                footer,
            }),
        ));
    }
    if hidden > 0 && shown.len() == 1 {
        rows.push(row(
            format!("turn:{}:load-earlier", turn.turn_id),
            RowKind::LoadEarlierResponse {
                hidden,
                load_all: hidden > ASSISTANT_MESSAGE_REVEAL_BATCH,
            },
        ));
    }
    for &n in &split.trailing {
        let notice = &turn.notices[response[n]];
        rows.push(row(notice.id.clone(), RowKind::Notice(notice.clone())));
    }
}

fn ungrouped_key(u: &Ungrouped) -> String {
    match u {
        Ungrouped::Notice(n) => format!("msg:{}", n.id),
        Ungrouped::Bash(b) => match &b.source {
            crate::bash::BashSource::Live(id) => format!("msg:bash:{id}"),
            crate::bash::BashSource::Recorded(id) => format!("msg:{id}"),
        },
        Ungrouped::Extension { row_key, .. } => format!("msg:{row_key}"),
        Ungrouped::Other { message_id } => format!("msg:{message_id}"),
    }
}

impl Timeline {
    /// The list rows under `view` (history folding, rails, windowing).
    pub fn rows(&self, view: &ViewStates) -> Vec<Row> {
        let history_turns = self
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Turn { tail: false, .. }))
            .count();
        let mut folded = Vec::new();
        let mut body = Vec::new();
        let mut ordinal = 0;
        for block in &self.blocks {
            match *block {
                Block::Turn { index, tail } => {
                    if !tail {
                        let fold = should_fold_history_turn(
                            ordinal,
                            history_turns,
                            view.revealed_older_turns,
                        );
                        ordinal += 1;
                        if fold {
                            folded.push(self.turns()[index].turn_id.clone());
                            continue;
                        }
                    }
                    let turn = &self.turns()[index];
                    turn_rows(self, index, view.view(turn, &self.live[index]), &mut body);
                }
                Block::Ungrouped(u) => {
                    let item = &self.ungrouped[u];
                    body.push(Row {
                        key: ungrouped_key(item),
                        turn_id: None,
                        kind: RowKind::Ungrouped(item.clone()),
                    });
                }
            }
        }
        if folded.is_empty() {
            return body;
        }
        let mut rows = Vec::with_capacity(body.len() + 1);
        rows.push(Row {
            key: "history-gate".to_owned(),
            turn_id: None,
            kind: RowKind::HistoryGate { turn_ids: folded },
        });
        rows.extend(body);
        rows
    }
}
