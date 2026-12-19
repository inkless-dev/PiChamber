//! The session timeline: overlays, turn projection, session working state
//! and the static/tail entry layout of `MessageList.tsx`
//! (`buildStaticRenderEntries`, the streaming tail and trailing ungrouped
//! entries). [`TimelineCache`] re-projects incrementally
//! (`turnProjectionCache.ts` + `useTurnRecords`).

use std::borrow::Cow;
use std::sync::Arc;

use pc_protocol::BASH_CUSTOM_TYPE;
use pc_protocol::model::BashRecordedDetails;
use pc_sync::{Lifecycle, Ms, SessionChange, Transcript};

use crate::bash::BashRow;
use crate::entry::{Entry, EntryRole, EntrySource, entries_from_transcript};
use crate::overlay::{
    DEFAULT_RETRY_MESSAGE, apply_bash, apply_compaction, apply_notices, apply_retry,
};
use crate::turns::{Reuse, StreamPhase, TurnOptions, TurnProjection, TurnRecord, project_turns};
use crate::working::{
    Connection, SessionWorking, Transport, TurnWorkingInputs, WorkingInputs, session_working,
    should_show_turn_working_status, turn_streaming_assistant,
};

/// Which mid-turn responses the body shows (`showAllAgentResponses`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentResponses {
    /// Only the final answer; progress text stays in the rail.
    #[default]
    Final,
    /// Every mid-turn response also shows in the body, muted.
    All,
}

/// Inputs beside the transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectOptions {
    pub agent_responses: AgentResponses,
    pub connection: Connection,
    pub transport: Transport,
    /// A plain prompt still waits for its echo (`useSessionAwaitingPromptEcho`).
    pub awaiting_prompt_echo: bool,
    /// When this client first saw the current retry state
    /// (`retryFallbackTimestamp`); places a synthetic retry notice.
    pub retry_observed_at: Ms,
}

impl Default for ProjectOptions {
    fn default() -> Self {
        Self {
            agent_responses: AgentResponses::Final,
            connection: Connection::Ready,
            transport: Transport::Verified,
            awaiting_prompt_echo: false,
            retry_observed_at: 0.0,
        }
    }
}

impl ProjectOptions {
    fn turn_options(&self) -> TurnOptions {
        TurnOptions {
            show_justification: true,
            reveal_all: self.agent_responses == AgentResponses::All,
            merge_hidden_users: true,
        }
    }
}

/// Session-derived state of one turn (`TurnBlock`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnLive {
    /// `resolveTurnStreamingAssistantId`.
    pub streaming_assistant: Option<String>,
    /// The turn shows live working status (`shouldShowTurnWorkingStatus`).
    pub live: bool,
    /// Latest turn last seen working while the transport is unverified.
    pub awaiting_recovery: bool,
    /// The authoritative live message belongs to this turn.
    pub owns_active_stream: bool,
}

/// A row outside every turn.
#[derive(Debug, Clone, PartialEq)]
pub enum Ungrouped {
    Notice(crate::turns::TurnNotice),
    Bash(BashRow),
    /// An extension message (`ExtensionNoteRow` / `ExtensionMessageCard`).
    Extension {
        message_id: String,
        row_key: String,
        custom_type: String,
        has_render: bool,
    },
    /// A non-assistant role Pi does not send.
    Other {
        message_id: String,
    },
}

/// One block of the list before history folding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// A turn; `tail` is the last turn (`streamingTurn`).
    Turn { index: usize, tail: bool },
    /// An index into [`Timeline::ungrouped`].
    Ungrouped(usize),
}

/// A projected session.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub session_id: String,
    pub working: SessionWorking,
    /// The reducer's live assistant (`selectStreamingAssistantMessageId`).
    pub active_streaming_id: Option<String>,
    pub awaiting_prompt_echo: bool,
    /// `extensionWorking`: message override, or hidden.
    pub extension_working: ExtensionWorkingState,
    pub projection: TurnProjection,
    pub live: Vec<TurnLive>,
    pub ungrouped: Vec<Ungrouped>,
    /// Display order: static history, the tail turn, trailing rows.
    pub blocks: Vec<Block>,
    /// Transcript version this was built from.
    pub version: u64,
}

/// `extensionWorking` for the live status line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ExtensionWorkingState {
    #[default]
    Default,
    /// The extension replaced the status text (ANSI stripped).
    Message(String),
    /// The extension hid the working indicator.
    Hidden,
}

/// Remove ANSI escape sequences (`stripAnsi`).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\u{7}' || (n == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

impl Timeline {
    pub fn turns(&self) -> &[Arc<TurnRecord>] {
        &self.projection.turns
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

fn ungrouped_of(entry: &Entry<'_>) -> Ungrouped {
    match entry.source {
        EntrySource::Notice(n) => Ungrouped::Notice(crate::turns::TurnNotice {
            id: entry.id.to_string(),
            level: n.level.clone(),
            text: n.message.clone(),
            created_at: n.created_at,
        }),
        EntrySource::Bash(e) => Ungrouped::Bash(BashRow::live(e)),
        EntrySource::Message(m) if entry.role == EntryRole::Extension => {
            let ext = m.extension.as_ref();
            let custom_type = ext.map(|x| x.custom_type.clone()).unwrap_or_default();
            if custom_type == BASH_CUSTOM_TYPE {
                let details = ext
                    .and_then(|x| x.details.clone())
                    .and_then(|d| serde_json::from_value::<BashRecordedDetails>(d).ok());
                if let Some(details) = details {
                    return Ungrouped::Bash(BashRow::recorded(&m.id, &details));
                }
            }
            Ungrouped::Extension {
                message_id: m.id.clone(),
                row_key: m.row_key.clone(),
                custom_type,
                has_render: ext.is_some_and(|x| x.render.is_some()),
            }
        }
        _ => Ungrouped::Other {
            message_id: entry.id.to_string(),
        },
    }
}

/// `buildStaticRenderEntries` + the tail and trailing entries: static turns
/// and the rows between them, the tail turn (or the last ungrouped row when
/// there is no turn), then rows after the tail turn.
pub fn layout(entries: &[Entry<'_>], projection: &TurnProjection) -> Vec<Block> {
    let turn_count = projection.turns.len();
    let by_entry: std::collections::HashMap<usize, usize> = projection
        .ungrouped
        .iter()
        .enumerate()
        .map(|(u, &entry)| (entry, u))
        .collect();
    let static_turns: std::collections::HashMap<usize, usize> = projection
        .turns
        .iter()
        .take(turn_count.saturating_sub(1))
        .enumerate()
        .map(|(i, t)| (t.user_entry, i))
        .collect();
    let ungrouped_pos = |entry: usize| by_entry.get(&entry).copied();
    let tail_user = projection.turns.last().map(|t| t.user_entry);
    let tail_ungrouped = match (tail_user, entries.len().checked_sub(1)) {
        (None, Some(last)) => ungrouped_pos(last),
        _ => None,
    };
    let mut blocks = Vec::new();
    let mut trailing = Vec::new();
    let mut after_tail = false;
    for (index, _) in entries.iter().enumerate() {
        if Some(index) == tail_user {
            after_tail = true;
            continue;
        }
        if let Some(&turn) = static_turns.get(&index) {
            blocks.push(Block::Turn {
                index: turn,
                tail: false,
            });
            continue;
        }
        let Some(u) = ungrouped_pos(index) else {
            continue;
        };
        if Some(u) == tail_ungrouped {
            continue;
        }
        if after_tail {
            trailing.push(Block::Ungrouped(u));
        } else {
            blocks.push(Block::Ungrouped(u));
        }
    }
    if turn_count > 0 {
        blocks.push(Block::Turn {
            index: turn_count - 1,
            tail: true,
        });
    } else if let Some(u) = tail_ungrouped {
        blocks.push(Block::Ungrouped(u));
    }
    blocks.extend(trailing);
    blocks
}

/// Project a transcript. `previous` and `dirty_from` enable turn reuse.
pub fn project(
    t: &Transcript,
    options: &ProjectOptions,
    previous: Option<&Timeline>,
    dirty_from: Option<usize>,
) -> Timeline {
    let mut entries = entries_from_transcript(t);
    let pending_assistant = entries
        .last()
        .is_some_and(|e| e.role == EntryRole::Assistant && !e.is_completed());
    let active_streaming_id = t.streaming_assistant().map(|m| m.id.clone());
    if let Lifecycle::Retry(info) = t.lifecycle() {
        let message = info
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(DEFAULT_RETRY_MESSAGE);
        apply_retry(
            &mut entries,
            t.session_id(),
            Cow::Owned(message.to_owned()),
            options.retry_observed_at,
        );
    }
    if let Some(compaction) = t.compaction() {
        apply_compaction(&mut entries, t.session_id(), compaction);
    }
    let ext = t.extensions();
    let mut entries = apply_notices(entries, ext.notices.iter());
    apply_bash(&mut entries, &ext.bash);

    let projection = project_turns(
        &entries,
        options.turn_options(),
        t.directory(),
        Reuse {
            previous: previous.map(|p| &p.projection),
            dirty_from,
        },
    );
    let authoritative = matches!(
        t.lifecycle(),
        Lifecycle::Busy { command: None } | Lifecycle::Retry(_)
    );
    let working = session_working(WorkingInputs {
        connection: options.connection,
        transport: options.transport,
        authoritative_working: authoritative,
        pending_assistant,
        retained_stream: active_streaming_id.is_some(),
    });
    let active = active_streaming_id.as_deref();
    let last = projection.turns.len().checked_sub(1);
    let live = projection
        .turns
        .iter()
        .enumerate()
        .map(|(index, turn)| {
            let streaming = turn_streaming_assistant(
                active,
                turn.assistants.iter().map(|a| (a.id.as_str(), a.completed)),
            );
            let owns = turn.contains(active);
            let is_last = Some(index) == last;
            TurnLive {
                streaming_assistant: streaming.map(str::to_owned),
                live: should_show_turn_working_status(TurnWorkingInputs {
                    is_last_turn: is_last,
                    session_working: working == SessionWorking::Working,
                    turn_in_active_stream: turn.stream.phase == StreamPhase::Streaming && owns,
                    active_streaming_id: active,
                    steering: turn.is_steering(),
                    awaiting_prompt_echo: options.awaiting_prompt_echo,
                }),
                awaiting_recovery: is_last && working == SessionWorking::AwaitingRecovery,
                owns_active_stream: owns,
            }
        })
        .collect();
    let ungrouped = projection
        .ungrouped
        .iter()
        .map(|&i| ungrouped_of(&entries[i]))
        .collect();
    let blocks = layout(&entries, &projection);
    let extension_working = match &ext.working {
        Some(w) if w.visible == Some(false) => ExtensionWorkingState::Hidden,
        Some(w) => match w.message.as_deref().filter(|m| !m.is_empty()) {
            Some(m) => ExtensionWorkingState::Message(strip_ansi(m)),
            None => ExtensionWorkingState::Default,
        },
        None => ExtensionWorkingState::Default,
    };
    Timeline {
        session_id: t.session_id().to_owned(),
        working,
        active_streaming_id,
        awaiting_prompt_echo: options.awaiting_prompt_echo,
        extension_working,
        projection,
        live,
        ungrouped,
        blocks,
        version: t.version(),
    }
}

/// What changed since the last update (fold [`SessionChange`]s together).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dirty {
    /// Unknown: re-hydrate every turn.
    All,
    /// Messages from this index on may have changed.
    From(usize),
    /// Only session-level state changed (lifecycle, notices, overlays).
    Session,
}

impl From<&SessionChange> for Dirty {
    fn from(change: &SessionChange) -> Self {
        change.dirty_from.map_or(Dirty::Session, Dirty::From)
    }
}

impl Dirty {
    /// Combine two pending changes.
    pub fn merge(self, other: Dirty) -> Dirty {
        match (self, other) {
            (Dirty::All, _) | (_, Dirty::All) => Dirty::All,
            (Dirty::From(a), Dirty::From(b)) => Dirty::From(a.min(b)),
            (Dirty::From(a), Dirty::Session) | (Dirty::Session, Dirty::From(a)) => Dirty::From(a),
            (Dirty::Session, Dirty::Session) => Dirty::Session,
        }
    }
}

/// Incremental projection for one session view.
///
/// Turns whose members are all before the dirty index and whose cheap
/// signature (ids, completion, errors, streaming flags, part counts) is
/// unchanged are reused by reference; only the rest re-hydrate. A streaming
/// text delta therefore re-hydrates just the tail turn.
#[derive(Debug, Default)]
pub struct TimelineCache {
    timeline: Option<Timeline>,
    options: Option<ProjectOptions>,
    /// Turns re-hydrated by the last update (diagnostics).
    pub last_hydrated: usize,
}

impl TimelineCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn timeline(&self) -> Option<&Timeline> {
        self.timeline.as_ref()
    }

    /// Re-project after `dirty`. A different session or projection-relevant
    /// option re-hydrates everything.
    pub fn update(&mut self, t: &Transcript, options: &ProjectOptions, dirty: Dirty) -> &Timeline {
        let previous = self.timeline.take().filter(|p| {
            p.session_id == t.session_id()
                && self
                    .options
                    .as_ref()
                    .is_some_and(|o| o.agent_responses == options.agent_responses)
        });
        let (previous, dirty_from) = match dirty {
            Dirty::All => (None, None),
            Dirty::From(index) => (previous, Some(index)),
            Dirty::Session => (previous, None),
        };
        let next = project(t, options, previous.as_ref(), dirty_from);
        self.last_hydrated = next.projection.turns.len() - next.projection.reused;
        self.options = Some(options.clone());
        self.timeline.insert(next)
    }

    pub fn clear(&mut self) {
        self.timeline = None;
        self.options = None;
    }
}
