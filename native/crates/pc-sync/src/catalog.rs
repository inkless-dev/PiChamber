//! Metadata-only session catalog (`sync/pi-session-catalog.ts`, reduced to
//! what the chat MVP needs): rows survive transcript eviction, carry the
//! lifecycle mirror for the sidebar, and keep per-directory list status so a
//! failed list never reads as an empty one.

use std::collections::{BTreeMap, HashMap, HashSet};

use pc_protocol::model::{PendingInputSummary, Session};
use pc_protocol::rest::SessionListItem;

use crate::model::{Lifecycle, Ms};

/// Pending blocking input for a session.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum PendingInput {
    /// Never observed (or reset by an epoch change).
    #[default]
    Unknown,
    /// Authoritatively nothing pending.
    Nothing,
    Waiting(PendingInputSummary),
}

impl PendingInput {
    pub fn from_wire(pending: Option<&PendingInputSummary>) -> Self {
        pending.map_or(Self::Nothing, |p| Self::Waiting(p.clone()))
    }
}

/// Directory list status (`listStatusByDirectory`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ListStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    /// The last list failed; prior rows are kept.
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub id: String,
    pub directory: String,
    pub title: Option<String>,
    pub parent_id: Option<String>,
    pub archived: bool,
    pub created_at: Ms,
    pub updated_at: Ms,
    /// Authoritative transcript length; `None` is unknown, never empty.
    pub message_count: Option<u64>,
    pub preview: Option<String>,
    /// Mirror of the live lifecycle (`busy`/`retry` drive sidebar spinners).
    pub lifecycle: Lifecycle,
    pub pending_input: PendingInput,
}

impl CatalogEntry {
    pub fn stub(id: &str, directory: &str) -> Self {
        Self {
            id: id.to_owned(),
            directory: directory.to_owned(),
            title: None,
            parent_id: None,
            archived: false,
            created_at: 0.0,
            updated_at: 0.0,
            message_count: None,
            preview: None,
            lifecycle: Lifecycle::Idle,
            pending_input: PendingInput::Unknown,
        }
    }

    /// Adopt a session record's metadata. Absent counts keep the known one.
    pub(crate) fn adopt_session(&mut self, session: &Session) {
        self.directory.clone_from(&session.directory);
        self.title.clone_from(&session.title);
        self.parent_id.clone_from(&session.parent_id);
        self.archived =
            session.time_archived.is_some_and(|t| t > 0.0) || session.archived == Some(true);
        self.created_at = session.created_at;
        self.updated_at = self.updated_at.max(session.updated_at);
        if session.message_count.is_some() {
            self.message_count = session.message_count;
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub(crate) by_id: HashMap<String, CatalogEntry>,
    pub(crate) list_status: BTreeMap<String, ListStatus>,
    /// Rows hidden while a delete is in flight (optimistic; see
    /// `session_ops.rs`). `get` still finds them.
    pub(crate) hidden: HashSet<String>,
}

impl Catalog {
    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.by_id.get(id)
    }

    /// Every visible row (rows of a session being deleted are hidden).
    pub fn entries(&self) -> impl Iterator<Item = &CatalogEntry> {
        self.by_id.values().filter(|e| !self.hidden.contains(&e.id))
    }

    /// Rows listed under `directory`, newest first.
    pub fn directory(&self, directory: &str) -> Vec<&CatalogEntry> {
        let mut rows: Vec<_> = self
            .by_id
            .values()
            .filter(|e| e.directory == directory && !self.hidden.contains(&e.id))
            .collect();
        rows.sort_by(|a, b| {
            b.updated_at
                .total_cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        rows
    }

    pub fn list_status(&self, directory: &str) -> ListStatus {
        self.list_status.get(directory).cloned().unwrap_or_default()
    }

    pub fn known_directories(&self) -> impl Iterator<Item = &str> {
        self.list_status.keys().map(String::as_str)
    }

    pub(crate) fn upsert_stub(&mut self, id: &str, directory: &str) -> &mut CatalogEntry {
        self.by_id
            .entry(id.to_owned())
            .or_insert_with(|| CatalogEntry::stub(id, directory))
    }

    /// Mirror a lifecycle. Returns true when the row changed.
    pub(crate) fn mirror_lifecycle(
        &mut self,
        id: &str,
        directory: &str,
        lifecycle: &Lifecycle,
    ) -> bool {
        let entry = self.upsert_stub(id, directory);
        if entry.lifecycle == *lifecycle {
            return false;
        }
        entry.lifecycle = lifecycle.clone();
        true
    }

    pub(crate) fn remove(&mut self, id: &str) -> bool {
        self.hidden.remove(id);
        self.by_id.remove(id).is_some()
    }

    /// Commit a successful list for `directory`. `keep` says whether a row
    /// omitted by the list must survive (live or locally mutated rows);
    /// `accept_live` gates the row's `live` lifecycle observation.
    pub(crate) fn apply_list(
        &mut self,
        directory: &str,
        items: &[SessionListItem],
        mut skip: impl FnMut(&str) -> bool,
        mut accept_live: impl FnMut(&SessionListItem) -> bool,
        mut keep: impl FnMut(&CatalogEntry) -> bool,
        mut preserve: impl FnMut(&str) -> (bool, bool),
    ) {
        let listed: Vec<&str> = items.iter().map(|item| item.session.id.as_str()).collect();
        self.by_id.retain(|id, entry| {
            entry.directory != directory || listed.contains(&id.as_str()) || keep(entry)
        });
        for item in items {
            if skip(&item.session.id) {
                continue;
            }
            let accept = accept_live(item);
            // A list that started before a local or event title/archive
            // change cannot overrule it (`preserve` = (title, archived)).
            let (keep_title, keep_archived) = preserve(&item.session.id);
            let entry = self.upsert_stub(&item.session.id, directory);
            let (title, archived) = (entry.title.clone(), entry.archived);
            entry.adopt_session(&item.session);
            if keep_title {
                entry.title = title;
            }
            if keep_archived {
                entry.archived = archived;
            }
            entry.updated_at = entry.updated_at.max(item.updated_at);
            if item.preview.is_some() {
                entry.preview.clone_from(&item.preview);
            }
            if let Some(live) = item.live.as_ref().filter(|_| accept) {
                entry.lifecycle = Lifecycle::from_wire(
                    &live.lifecycle,
                    live.retry.as_ref(),
                    live.command.as_deref(),
                );
            }
            if let Some(input) = &item.input_state {
                entry.pending_input = PendingInput::from_wire(input.pending.as_ref());
            }
        }
        self.list_status
            .insert(directory.to_owned(), ListStatus::Ready);
    }
}
