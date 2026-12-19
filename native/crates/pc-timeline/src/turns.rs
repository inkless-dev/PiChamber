//! Turn grouping: `projectTurnRecords.ts` and `projectTurnIndexes.ts`.
//!
//! Turns are keyed by their user message. Hydrating a turn (summary,
//! activity, stream state) is the only per-part work; a turn whose members
//! did not change is reused from the previous projection (`canReuseTurn`).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use pc_protocol::NotifyLevel;
use pc_sync::{Delivery, Ms};

use crate::activity::{
    ActivityGroup, ActivityInput, ActivityKind, ActivityRecord, ActivitySummary, SummarySource,
    project_activity, project_summary, summarize,
};
use crate::body::{AssistantBody, BodyPart, assistant_body, user_body};
use crate::entry::{Entry, EntryError, EntryRole, EntrySource, PartsSource};

/// How a turn's stream ended (`TurnStreamState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamPhase {
    /// An assistant has not completed.
    Streaming,
    Settled,
    /// A later user message (a steer) ended it (`settledReason: 'steered'`).
    Steered,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnStream {
    pub phase: StreamPhase,
    /// More than one assistant attempt (`isRetrying`).
    pub retried: bool,
    pub started_at: Option<Ms>,
    pub completed_at: Option<Ms>,
    pub duration_ms: Option<Ms>,
}

/// Whether the turn's user message superseded a running turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOrigin {
    Prompt,
    Steer,
}

/// A live notice inside a running turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnNotice {
    pub id: String,
    pub level: NotifyLevel,
    pub text: String,
    pub created_at: Ms,
}

/// One assistant message of a turn.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantRef {
    pub id: String,
    pub row_key: String,
    pub created_at: Option<Ms>,
    /// `isAssistantMessageCompleted`.
    pub completed: bool,
    /// Position in the projected entry list.
    pub entry: usize,
    pub body: AssistantBody,
}

/// `TurnRecord`.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRecord {
    pub turn_id: String,
    pub origin: TurnOrigin,
    pub user_id: String,
    pub user_row_key: String,
    pub user_entry: usize,
    pub user_created_at: Option<Ms>,
    /// The user bubble and attachments.
    pub user_body: Vec<BodyPart>,
    /// The user row is a local send the server has not echoed yet.
    pub user_delivery: Delivery,
    /// Hidden user messages merged into this turn.
    pub merged_user_ids: Vec<String>,
    pub header_message_id: Option<String>,
    pub assistants: Vec<AssistantRef>,
    pub notices: Vec<TurnNotice>,
    pub activity: Vec<ActivityRecord>,
    pub segments: Vec<ActivityGroup>,
    pub revealed: HashSet<String>,
    pub summary: Option<SummarySource>,
    pub has_tools: bool,
    pub has_reasoning: bool,
    pub activity_summary: ActivitySummary,
    pub stream: TurnStream,
    /// Stream state before steering boundaries (reuse input).
    base_stream: TurnStream,
    /// Fingerprint of the members, for reuse.
    signature: u64,
    /// Highest transcript message index among the members.
    max_message_index: Option<usize>,
}

impl TurnRecord {
    pub fn is_steering(&self) -> bool {
        self.origin == TurnOrigin::Steer
    }

    pub fn contains(&self, message_id: Option<&str>) -> bool {
        message_id
            .is_some_and(|id| self.user_id == id || self.assistants.iter().any(|a| a.id == id))
    }

    /// `hasFinalAnswerText` (TurnItem): a summary that is not progress text.
    pub fn has_final_text(&self) -> bool {
        self.summary.as_ref().is_some_and(|s| {
            !self
                .activity
                .iter()
                .any(|a| a.id == s.part_id && a.kind == ActivityKind::Justification)
        })
    }
}

/// Options that change projection output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnOptions {
    pub show_justification: bool,
    pub reveal_all: bool,
    pub merge_hidden_users: bool,
}

impl Default for TurnOptions {
    fn default() -> Self {
        Self {
            show_justification: true,
            reveal_all: false,
            merge_hidden_users: true,
        }
    }
}

/// `TurnProjectionResult`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnProjection {
    /// Shared so unchanged turns are reused without copying.
    pub turns: Vec<Arc<TurnRecord>>,
    /// Message id → turn index (`messageToTurnId`).
    pub message_turn: HashMap<String, usize>,
    /// Entry indexes of non-assistant entries outside every turn.
    pub ungrouped: Vec<usize>,
    /// Turns reused from the previous projection (diagnostics and tests).
    pub reused: usize,
}

impl TurnProjection {
    pub fn last_turn_id(&self) -> Option<&str> {
        self.turns.last().map(|t| t.turn_id.as_str())
    }

    pub fn turn(&self, id: &str) -> Option<&TurnRecord> {
        self.message_turn.get(id).map(|&i| &*self.turns[i])
    }

    pub fn is_ungrouped(&self, entries: &[Entry<'_>], id: &str) -> bool {
        self.ungrouped.iter().any(|&i| entries[i].id == id)
    }
}

struct Skeleton {
    user: usize,
    merged: Vec<usize>,
    assistants: Vec<usize>,
}

fn entry_signature(entry: &Entry<'_>, hasher: &mut impl Hasher) {
    entry.id.hash(hasher);
    entry.finish.hash(hasher);
    entry.completed_at.map(f64::to_bits).hash(hasher);
    match &entry.error {
        None => 0u8.hash(hasher),
        Some(EntryError::Assistant { code, message }) => (1u8, code, message).hash(hasher),
        Some(EntryError::Retry { message }) => (2u8, message).hash(hasher),
        Some(EntryError::Compaction(c)) => {
            (3u8, c.phase.as_str(), c.attempt, c.will_retry).hash(hasher);
            c.message.hash(hasher);
        }
    }
    if let EntrySource::Message(m) = entry.source {
        m.streaming.hash(hasher);
    }
    match entry.parts {
        PartsSource::Message(m) => m.parts.len().hash(hasher),
        PartsSource::List(list) => list.len().hash(hasher),
        PartsSource::None => 0usize.hash(hasher),
    }
}

fn hydrate(
    skeleton: &Skeleton,
    entries: &[Entry<'_>],
    options: TurnOptions,
    directory: &str,
    signature: u64,
) -> TurnRecord {
    let user = &entries[skeleton.user];
    let assistants: Vec<&Entry<'_>> = skeleton.assistants.iter().map(|&i| &entries[i]).collect();
    let summary = project_summary(&assistants);
    let activity = project_activity(
        &assistants,
        ActivityInput {
            turn_id: &user.id,
            summary: summary.as_ref(),
            show_justification: options.show_justification,
            reveal_all: options.reveal_all,
            directory,
        },
    );
    let tools = assistants
        .iter()
        .flat_map(|m| m.parts())
        .filter_map(|p| p.tool);
    let activity_summary = summarize(tools);
    // `buildTurnStreamState`.
    let started_at = user.created_at;
    let mut completed_at: Option<Ms> = None;
    let mut streaming = false;
    for a in &assistants {
        match a.completed_at {
            Some(c) => completed_at = Some(completed_at.unwrap_or(0.0).max(c)),
            None => streaming = true,
        }
    }
    let duration_ms = match (started_at, completed_at) {
        (Some(s), Some(c)) if c >= s => Some(c - s),
        _ => None,
    };
    let base_stream = TurnStream {
        phase: if streaming {
            StreamPhase::Streaming
        } else {
            StreamPhase::Settled
        },
        retried: assistants.len() > 1,
        started_at,
        completed_at,
        duration_ms,
    };
    let rail_ids: HashSet<&str> = activity
        .parts
        .iter()
        .filter(|a| !activity.revealed.contains(&a.id))
        .map(|a| a.id.as_str())
        .collect();
    let assistant_refs = skeleton
        .assistants
        .iter()
        .map(|&i| AssistantRef {
            id: entries[i].id.to_string(),
            row_key: entries[i].row_key.to_string(),
            created_at: entries[i].created_at,
            completed: entries[i].is_completed(),
            entry: i,
            body: assistant_body(&entries[i], &rail_ids, &activity.revealed),
        })
        .collect();
    let members = std::iter::once(skeleton.user)
        .chain(skeleton.merged.iter().copied())
        .chain(skeleton.assistants.iter().copied());
    TurnRecord {
        turn_id: user.id.to_string(),
        origin: TurnOrigin::Prompt,
        user_id: user.id.to_string(),
        user_row_key: user.row_key.to_string(),
        user_entry: skeleton.user,
        user_created_at: user.created_at,
        user_body: user_body(user),
        user_delivery: user.message().map_or(Delivery::Confirmed, |m| m.delivery),
        merged_user_ids: skeleton
            .merged
            .iter()
            .map(|&i| entries[i].id.to_string())
            .collect(),
        header_message_id: assistants.first().map(|a| a.id.to_string()),
        assistants: assistant_refs,
        notices: Vec::new(),
        activity: activity.parts,
        segments: activity.segments,
        revealed: activity.revealed,
        summary,
        has_tools: activity.has_tools,
        has_reasoning: activity.has_reasoning,
        activity_summary,
        stream: base_stream,
        base_stream,
        signature,
        max_message_index: members.filter_map(|i| entries[i].message_index).max(),
    }
}

/// Reuse rules for [`project_turns`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Reuse<'p> {
    pub previous: Option<&'p TurnProjection>,
    /// Transcript messages at or after this index may have changed in ways
    /// the signature cannot see (text, tool state). `None`: none did.
    pub dirty_from: Option<usize>,
}

/// `projectTurnRecords`.
pub fn project_turns(
    entries: &[Entry<'_>],
    options: TurnOptions,
    directory: &str,
    reuse: Reuse<'_>,
) -> TurnProjection {
    let mut skeletons: Vec<Skeleton> = Vec::new();
    let mut turn_by_user: HashMap<&str, usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.role != EntryRole::User {
            continue;
        }
        if options.merge_hidden_users && !skeletons.is_empty() && entry.is_hidden_user() {
            let last = skeletons.len() - 1;
            turn_by_user.insert(&entry.id, last);
            skeletons[last].merged.push(index);
            continue;
        }
        turn_by_user.insert(&entry.id, skeletons.len());
        skeletons.push(Skeleton {
            user: index,
            merged: Vec::new(),
            assistants: Vec::new(),
        });
    }
    for (index, entry) in entries.iter().enumerate() {
        if entry.role != EntryRole::Assistant {
            continue;
        }
        if let Some(&turn) = entry.parent_id.and_then(|p| turn_by_user.get(p)) {
            skeletons[turn].assistants.push(index);
        }
    }
    // Notice ownership in display order: the span opened by the latest user.
    let mut notice_owner: HashMap<usize, usize> = HashMap::new();
    let mut current: Option<usize> = None;
    for (index, entry) in entries.iter().enumerate() {
        if entry.role == EntryRole::User {
            current = turn_by_user.get(entry.id.as_ref()).copied();
        } else if entry.is_notice()
            && let Some(turn) = current
        {
            notice_owner.insert(index, turn);
        }
    }

    let previous: HashMap<&str, &Arc<TurnRecord>> = reuse
        .previous
        .map(|p| p.turns.iter().map(|t| (t.turn_id.as_str(), t)).collect())
        .unwrap_or_default();
    let mut reused = 0;
    let mut turns: Vec<Arc<TurnRecord>> = skeletons
        .iter()
        .map(|skeleton| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for &i in std::iter::once(&skeleton.user)
                .chain(&skeleton.merged)
                .chain(&skeleton.assistants)
            {
                entry_signature(&entries[i], &mut hasher);
            }
            let signature = hasher.finish();
            let user_id = entries[skeleton.user].id.as_ref();
            if let Some(prev) = previous.get(user_id) {
                let clean = match (prev.max_message_index, reuse.dirty_from) {
                    (_, None) => true,
                    (Some(max), Some(dirty)) => max < dirty,
                    (None, Some(_)) => true,
                };
                if clean && prev.signature == signature {
                    reused += 1;
                    let mut turn = Arc::clone(prev);
                    let moved = turn.user_entry != skeleton.user
                        || turn
                            .assistants
                            .iter()
                            .zip(&skeleton.assistants)
                            .any(|(a, &i)| a.entry != i);
                    if moved {
                        // Entry positions shift when overlay rows move.
                        let t = Arc::make_mut(&mut turn);
                        t.user_entry = skeleton.user;
                        for (a, &i) in t.assistants.iter_mut().zip(&skeleton.assistants) {
                            a.entry = i;
                        }
                    }
                    return turn;
                }
            }
            Arc::new(hydrate(skeleton, entries, options, directory, signature))
        })
        .collect();

    // `applySteeringBoundaries`: each turn's base stream decides.
    let mut decorated: Vec<(TurnOrigin, TurnStream)> = turns
        .iter()
        .map(|t| (TurnOrigin::Prompt, t.base_stream))
        .collect();
    for index in 1..turns.len() {
        let Some(steer_at) = turns[index].base_stream.started_at else {
            continue;
        };
        let previous = turns[index - 1].base_stream;
        if previous.phase != StreamPhase::Streaming {
            continue;
        }
        decorated[index - 1].1 = TurnStream {
            phase: StreamPhase::Steered,
            completed_at: Some(steer_at),
            duration_ms: previous
                .started_at
                .filter(|&s| steer_at >= s)
                .map(|s| steer_at - s),
            ..previous
        };
        decorated[index].0 = TurnOrigin::Steer;
    }

    // `attachTurnNotices`: only while the owning turn runs.
    let mut buckets: Vec<Vec<TurnNotice>> = vec![Vec::new(); turns.len()];
    let mut grouped: HashSet<usize> = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(&owner) = notice_owner.get(&index) else {
            continue;
        };
        let EntrySource::Notice(notice) = entry.source else {
            continue;
        };
        if let Some(completed) = decorated[owner].1.completed_at
            && entry.created_at.is_none_or(|c| c > completed)
        {
            continue;
        }
        buckets[owner].push(TurnNotice {
            id: entry.id.to_string(),
            level: notice.level.clone(),
            text: notice.message.clone(),
            created_at: notice.created_at,
        });
        grouped.insert(index);
    }
    for ((turn, (origin, stream)), notices) in turns.iter_mut().zip(decorated).zip(buckets) {
        if turn.origin != origin || turn.stream != stream || turn.notices != notices {
            let t = Arc::make_mut(turn);
            t.origin = origin;
            t.stream = stream;
            t.notices = notices;
        }
    }

    let mut message_turn = HashMap::new();
    for (turn_index, turn) in turns.iter().enumerate() {
        message_turn.insert(turn.user_id.clone(), turn_index);
        for id in &turn.merged_user_ids {
            message_turn.insert(id.clone(), turn_index);
        }
        for a in &turn.assistants {
            message_turn.insert(a.id.clone(), turn_index);
        }
        for n in &turn.notices {
            message_turn.insert(n.id.clone(), turn_index);
        }
    }
    let ungrouped = entries
        .iter()
        .enumerate()
        .filter(|(i, e)| {
            e.role != EntryRole::Assistant && e.role != EntryRole::User && !grouped.contains(i)
        })
        .map(|(i, _)| i)
        .collect();
    TurnProjection {
        turns,
        message_turn,
        ungrouped,
        reused,
    }
}
