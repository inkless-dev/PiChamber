//! One resident session transcript: `PiReducerSessionState` from
//! `packages/ui/src/lib/pi/reducers/reducerTypes.ts`, with versioning for
//! views (§4.1, §5a rule 5).
//!
//! Messages are kept in `createdAt` order (stable for ties, like
//! `uniqueSessionMessages`). Every write records the earliest message index
//! it touched and whether it changed anything beyond growing text; the
//! store turns that into [`crate::SessionChange`] and bumps `version` /
//! `summary_version`.

use std::collections::{BTreeSet, HashMap, VecDeque};

use pc_protocol::extension::{
    ComposerControl, DialogPayload, ExtensionWidget, ExtensionWorking, PanelPayload,
};
use pc_protocol::model::{BashExecution, CompactionInfo, ModelRef, QueueDepths};
use pc_protocol::{NotifyLevel, ThinkingLevel};

use crate::model::{Lifecycle, Message, Ms};
use crate::ordered::OrderedMap;

/// Newest live notices kept per session (`MAX_EXTENSION_NOTICE_ITEMS`).
pub const MAX_NOTICES: usize = 50;
/// Newest extension errors kept per session (`MAX_EXTENSION_FEED_ITEMS`).
pub const MAX_EXTENSION_ERRORS: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: String,
    /// True when `id` came from the server (dedupes a replay after resync).
    pub server_id: bool,
    pub message: String,
    pub level: NotifyLevel,
    pub created_at: Ms,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionError {
    pub source: String,
    pub event: Option<String>,
    pub message: String,
    pub created_at: Ms,
}

/// Live extension state carried beside the transcript.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExtensionState {
    /// In arrival order (`Map` insertion order in React): an update keeps its
    /// place, a new key goes last, a clear removes it.
    pub statuses: OrderedMap<String>,
    /// In the server's order (`Map` insertion order in React): an update keeps its place,
    /// a new control goes last.
    pub controls: Vec<ComposerControl>,
    /// In arrival order, like `statuses`.
    pub widgets: OrderedMap<ExtensionWidget>,
    /// Live rail panels by id, in arrival order, as the wire sent them
    /// (`parseExtensionPanel` runs in pc-ext when a view reads them).
    pub panels: OrderedMap<PanelPayload>,
    pub dialogs: Vec<DialogPayload>,
    pub notices: VecDeque<Notice>,
    pub errors: VecDeque<ExtensionError>,
    pub title: Option<String>,
    pub working: Option<ExtensionWorking>,
    pub draft_tracked: bool,
    /// Ids of open `ctx.ui.custom()` surfaces (frames live in pc-ui later).
    pub surfaces: BTreeSet<String>,
    pub catalog_revision: u64,
    pub tree_revision: u64,
    /// User shell commands not yet recorded in the transcript.
    pub bash: Vec<BashExecution>,
}

/// Older history beyond the resident page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OlderPages {
    #[default]
    Complete,
    /// More pages exist; fetch with `?before=cursor`.
    More { cursor: String },
}

/// The transcript was read from disk because its sandbox cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnly {
    pub reason: Option<String>,
}

/// What one batch of writes did to a transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Pending {
    pub changed: bool,
    /// Something other than text growth changed (`summary_version` bumps).
    pub structural: bool,
    pub dirty_from: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Transcript {
    pub(crate) session_id: String,
    pub(crate) directory: String,
    pub(crate) lifecycle: Lifecycle,
    pub(crate) model: Option<ModelRef>,
    pub(crate) thinking: Option<ThinkingLevel>,
    pub(crate) extension_model_sequence: Option<u64>,
    pub(crate) queue: QueueDepths,
    pub(crate) compaction: Option<CompactionInfo>,
    pub(crate) read_only: Option<ReadOnly>,
    pub(crate) older: OlderPages,
    /// Cursor this transcript's content covers (`-1`: none).
    pub(crate) last_sequence: i64,
    pub(crate) messages: Vec<Message>,
    index: HashMap<String, usize>,
    /// Message ids that resolve to another canonical id (synthetic live ids
    /// landing on hydrated entries, echoed sends).
    pub(crate) aliases: HashMap<String, String>,
    /// toolCallId -> canonical message id.
    pub(crate) tools_by_call_id: HashMap<String, String>,
    /// Canonical ids of assistant messages that own live work.
    pub(crate) streaming: Vec<String>,
    pub(crate) ext: ExtensionState,
    version: u64,
    summary_version: u64,
    pub(crate) pending: Pending,
}

impl Transcript {
    pub fn new(session_id: impl Into<String>, directory: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            directory: directory.into(),
            lifecycle: Lifecycle::Idle,
            model: None,
            thinking: None,
            extension_model_sequence: None,
            queue: QueueDepths::default(),
            compaction: None,
            read_only: None,
            older: OlderPages::Complete,
            last_sequence: -1,
            messages: Vec::new(),
            index: HashMap::new(),
            aliases: HashMap::new(),
            tools_by_call_id: HashMap::new(),
            streaming: Vec::new(),
            ext: ExtensionState::default(),
            version: 0,
            summary_version: 0,
            pending: Pending::default(),
        }
    }

    // ------------------------------------------------------------ reads

    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn directory(&self) -> &str {
        &self.directory
    }
    pub fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }
    pub fn model(&self) -> Option<&ModelRef> {
        self.model.as_ref()
    }
    pub fn thinking(&self) -> Option<&ThinkingLevel> {
        self.thinking.as_ref()
    }
    pub fn extension_model_sequence(&self) -> Option<u64> {
        self.extension_model_sequence
    }
    pub fn queue(&self) -> QueueDepths {
        self.queue
    }
    pub fn compaction(&self) -> Option<&CompactionInfo> {
        self.compaction.as_ref()
    }
    pub fn read_only(&self) -> Option<&ReadOnly> {
        self.read_only.as_ref()
    }
    pub fn older(&self) -> &OlderPages {
        &self.older
    }
    pub fn last_sequence(&self) -> i64 {
        self.last_sequence
    }
    /// Messages in display order.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }
    pub fn extensions(&self) -> &ExtensionState {
        &self.ext
    }
    /// Remove a dialog this client answered (`dismissExtensionDialog`), without
    /// waiting for the daemon's dismiss event. Returns whether it was queued.
    pub fn dismiss_dialog(&mut self, request_id: &str) -> bool {
        let before = self.ext.dialogs.len();
        self.ext.dialogs.retain(|d| d.request_id != request_id);
        let removed = self.ext.dialogs.len() != before;
        if removed {
            self.mark_meta();
        }
        removed
    }
    /// Bumps on every change.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Bumps on every change except pure text/thinking growth.
    pub fn summary_version(&self) -> u64 {
        self.summary_version
    }
    /// Canonical ids of assistant messages with live work.
    pub fn streaming_message_ids(&self) -> &[String] {
        &self.streaming
    }

    /// Index of a message by canonical id or alias.
    pub fn position(&self, id: &str) -> Option<usize> {
        if let Some(&index) = self.index.get(id) {
            return Some(index);
        }
        self.aliases
            .get(id)
            .and_then(|canonical| self.index.get(canonical).copied())
    }

    pub fn message(&self, id: &str) -> Option<&Message> {
        self.position(id).map(|index| &self.messages[index])
    }

    /// Canonical id for an id or alias.
    pub fn canonical_id(&self, id: &str) -> Option<&str> {
        self.position(id)
            .map(|index| self.messages[index].id.as_str())
    }

    /// The live streaming assistant message, if any (latest by order).
    pub fn streaming_assistant(&self) -> Option<&Message> {
        self.messages
            .iter()
            .rev()
            .find(|m| self.streaming.contains(&m.id))
    }

    /// Messages to show: an empty errored assistant attempt is hidden when a
    /// later assistant reply to the same user turn succeeded
    /// (`recoveredErrorIdsFor` in `reducers/sessionProjection.ts`).
    pub fn visible_messages(&self) -> impl Iterator<Item = &Message> {
        let mut recovered_parents: Vec<&str> = Vec::new();
        let mut hidden = vec![false; self.messages.len()];
        for (index, message) in self.messages.iter().enumerate().rev() {
            if message.role != crate::model::Role::Assistant {
                continue;
            }
            let Some(parent) = message.parent_id.as_deref() else {
                continue;
            };
            let parent = self.canonical_id(parent).unwrap_or(parent);
            let has_content = !message.text.is_empty()
                || !message.thinking.is_empty()
                || !message.parts.is_empty();
            if message.error.is_some() && !has_content && recovered_parents.contains(&parent) {
                hidden[index] = true;
                continue;
            }
            if message.error.is_none() {
                recovered_parents.push(parent);
            }
        }
        self.messages
            .iter()
            .zip(hidden)
            .filter(|(_, hidden)| !hidden)
            .map(|(m, _)| m)
    }

    // ----------------------------------------------------------- writes

    pub(crate) fn mark_text(&mut self, index: usize) {
        self.pending.changed = true;
        self.pending.dirty_from = Some(self.pending.dirty_from.map_or(index, |d| d.min(index)));
    }

    pub(crate) fn mark_structure(&mut self, index: usize) {
        self.mark_text(index);
        self.pending.structural = true;
    }

    /// A change that is not tied to one message (lifecycle, model, ...).
    pub(crate) fn mark_meta(&mut self) {
        self.pending.changed = true;
        self.pending.structural = true;
    }

    /// Everything changed (hydration, reset).
    pub(crate) fn mark_all(&mut self) {
        self.mark_meta();
        self.pending.dirty_from = Some(0);
    }

    /// Fold pending writes into the versions. Returns what changed.
    pub(crate) fn take_pending(&mut self) -> Option<Pending> {
        let pending = std::mem::take(&mut self.pending);
        if !pending.changed {
            return None;
        }
        self.version += 1;
        if pending.structural {
            self.summary_version += 1;
        }
        Some(pending)
    }

    /// Carry versions over from the transcript this one replaces, so they
    /// stay monotonic across hydration.
    pub(crate) fn continue_versions(&mut self, previous: &Transcript) {
        self.version = self.version.max(previous.version);
        self.summary_version = self.summary_version.max(previous.summary_version);
    }

    pub(crate) fn rebuild_index(&mut self) {
        self.index.clear();
        for (position, message) in self.messages.iter().enumerate() {
            self.index.insert(message.id.clone(), position);
        }
    }

    /// Insert in `createdAt` order (after equal timestamps). Returns the
    /// position. An existing id is replaced in place.
    pub(crate) fn insert_message(&mut self, message: Message) -> usize {
        if let Some(&existing) = self.index.get(&message.id) {
            self.messages[existing] = message;
            self.mark_structure(existing);
            return existing;
        }
        let position = self
            .messages
            .partition_point(|m| m.created_at <= message.created_at);
        self.messages.insert(position, message);
        self.rebuild_index();
        self.mark_structure(position);
        position
    }

    /// Re-establish `createdAt` order after a timestamp changed. Returns the
    /// earliest position that moved.
    pub(crate) fn resort(&mut self) -> Option<usize> {
        let ordered = self
            .messages
            .windows(2)
            .all(|w| w[0].created_at <= w[1].created_at);
        if ordered {
            return None;
        }
        let before: Vec<String> = self.messages.iter().map(|m| m.id.clone()).collect();
        self.messages
            .sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
        self.rebuild_index();
        let first = before
            .iter()
            .zip(&self.messages)
            .position(|(id, m)| *id != m.id);
        if let Some(first) = first {
            self.mark_structure(first);
        }
        first
    }

    pub(crate) fn add_streaming(&mut self, id: &str) {
        if !self.streaming.iter().any(|s| s == id) {
            self.streaming.push(id.to_owned());
        }
    }

    pub(crate) fn remove_streaming(&mut self, id: &str) {
        self.streaming.retain(|s| s != id);
    }

    pub(crate) fn alias(&mut self, alias: &str, canonical: &str) {
        if alias != canonical && !self.index.contains_key(alias) {
            self.aliases.insert(alias.to_owned(), canonical.to_owned());
        }
    }

    /// Latest user message (`baselineUserMessageId` and synthetic parents).
    pub(crate) fn last_user(&self) -> Option<&Message> {
        self.messages
            .iter()
            .rev()
            .find(|m| m.role == crate::model::Role::User)
    }
}
