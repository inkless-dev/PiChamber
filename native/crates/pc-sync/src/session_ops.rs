//! Session operations: create, rename, archive, delete, and the queued-send
//! view. Port of `create`, `rename`, `archive`, `remove`, `unarchiveForSend`
//! (`apps/pi-session-store.ts`) with the rules of `sync-state-invariants`.
//!
//! Each operation is `begin_*` (optimistic change plus a ticket the caller
//! POSTs with) then `on_*_result` (reconcile or roll back). Every optimistic
//! change keeps a shadow of the previous value:
//!
//! - **Rename** is optimistic here (React commits after the PATCH). An
//!   authoritative `session.updated` or a list that started after the rename
//!   wins and disables rollback; a failure restores the previous title only
//!   for the newest rename and only while no authoritative title arrived.
//! - **Archive** follows React: optimistic, rolled back by the newest write
//!   only.
//! - **Delete** hides the row while the DELETE is in flight (React waits);
//!   the tombstone lands only on success (or a `session.deleted` event). A
//!   failure shows the row again.
//! - Lists that started before a title/archive change cannot overwrite it
//!   (mutation revisions captured at `begin_list`).

use std::collections::{HashMap, HashSet};

use pc_protocol::SendKind;
use pc_protocol::rest::SessionDetailResponse;

use crate::changes::Changes;
use crate::lifecycle::{LoadError, Rejected};
use crate::outbox::{OutboxEntry, SendState};
use crate::store::Store;

/// Why an operation cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOpRefused {
    /// The session is deleted.
    Deleted,
    /// No catalog row (or transcript) for the id.
    Unknown,
    /// Empty after trimming.
    InvalidTitle,
    /// A delete for this session is already in flight.
    Deleting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameTicket {
    pub session_id: String,
    /// Trimmed; send this.
    pub title: String,
    revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveTicket {
    pub session_id: String,
    pub archived: bool,
    /// The row's directory, for the request body.
    pub directory: Option<String>,
    revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteTicket {
    pub session_id: String,
    /// The row's directory, for the `?directory=` query.
    pub directory: Option<String>,
    revision: u64,
}

#[derive(Debug, Clone)]
struct TitleShadow {
    previous: Option<String>,
    optimistic: String,
    revision: u64,
    authoritative: bool,
}

#[derive(Debug, Clone)]
struct ArchiveShadow {
    previous: bool,
    optimistic: bool,
    revision: u64,
    authoritative: bool,
}

/// Local, unconfirmed session mutations.
#[derive(Debug, Default)]
pub(crate) struct SessionOps {
    seq: u64,
    titles: HashMap<String, TitleShadow>,
    archives: HashMap<String, ArchiveShadow>,
    /// Revision of the newest title / archive change per session, kept past
    /// the request so a stale list cannot undo it.
    title_mutated: HashMap<String, u64>,
    archived_mutated: HashMap<String, u64>,
    deleting: HashMap<String, u64>,
    /// Created here and not yet seen in a list.
    local_rows: HashSet<String>,
    list_started: HashMap<String, u64>,
    /// Operation id -> the archive revision a send cleared for itself.
    send_unarchive: HashMap<String, (String, u64)>,
}

impl SessionOps {
    fn bump(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    pub(crate) fn begin_list(&mut self, directory: &str) {
        self.list_started.insert(directory.to_owned(), self.seq);
    }

    pub(crate) fn abandon_list(&mut self, directory: &str) {
        self.list_started.remove(directory);
    }

    /// Revision a list for `directory` started at. A list without a recorded
    /// start is treated as newer than everything (no protection).
    pub(crate) fn take_list_start(&mut self, directory: &str) -> u64 {
        self.list_started.remove(directory).unwrap_or(u64::MAX)
    }

    /// (title, archived) of a row a list started at `started` must not touch.
    pub(crate) fn preserve(&self, id: &str, started: u64) -> (bool, bool) {
        (
            self.title_mutated.get(id).is_some_and(|&r| r > started),
            self.archived_mutated.get(id).is_some_and(|&r| r > started),
        )
    }

    /// A list adopted `id`: anything it did not preserve is authoritative.
    pub(crate) fn list_covered(&mut self, id: &str, started: u64) {
        let (title, archived) = self.preserve(id, started);
        if !title {
            if let Some(shadow) = self.titles.get_mut(id) {
                shadow.authoritative = true;
            }
            if self.title_mutated.get(id).is_some_and(|&r| r <= started) {
                self.title_mutated.remove(id);
            }
        }
        if !archived {
            if let Some(shadow) = self.archives.get_mut(id) {
                shadow.authoritative = true;
            }
            if self.archived_mutated.get(id).is_some_and(|&r| r <= started) {
                self.archived_mutated.remove(id);
            }
        }
        self.local_rows.remove(id);
    }

    pub(crate) fn is_local_row(&self, id: &str) -> bool {
        self.local_rows.contains(id)
    }

    /// `session.updated` carried the server's title.
    pub(crate) fn on_title_event(&mut self, id: &str) {
        if let Some(shadow) = self.titles.get_mut(id) {
            shadow.authoritative = true;
        }
        let revision = self.bump();
        self.title_mutated.insert(id.to_owned(), revision);
    }

    /// `session.archive`: the server's archive store spoke.
    pub(crate) fn on_archive_event(&mut self, id: &str) {
        if let Some(shadow) = self.archives.get_mut(id) {
            shadow.authoritative = true;
        }
    }

    /// Re-apply in-flight optimistic values over a fetched record.
    pub(crate) fn overlay(&self, entry: &mut crate::catalog::CatalogEntry) {
        if let Some(shadow) = self.titles.get(&entry.id).filter(|s| !s.authoritative) {
            entry.title = Some(shadow.optimistic.clone());
        }
        if let Some(shadow) = self.archives.get(&entry.id).filter(|s| !s.authoritative) {
            entry.archived = shadow.optimistic;
        }
    }

    pub(crate) fn forget(&mut self, id: &str) {
        self.titles.remove(id);
        self.archives.remove(id);
        self.title_mutated.remove(id);
        self.archived_mutated.remove(id);
        self.deleting.remove(id);
        self.local_rows.remove(id);
        self.send_unarchive.retain(|_, (session, _)| session != id);
    }
}

/// Queued sends shown as chips.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueuedChips {
    /// Steering messages waiting: the larger of the server's depth and this
    /// client's own unechoed steers (the depth event may lag the POST reply;
    /// another client's messages only show as a count).
    pub steering: u32,
    pub follow_up: u32,
    /// This client's own unechoed steer/follow-up sends, oldest first, with
    /// their text. A chip leaves when the user echo arrives or the send fails.
    pub items: Vec<QueuedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedItem {
    pub operation_id: String,
    pub kind: SendKind,
    pub text: String,
    /// `Pending`, `Accepted` or `Unconfirmed`.
    pub state: SendState,
}

fn is_queued_kind(kind: &SendKind) -> bool {
    matches!(kind, SendKind::Steer | SendKind::FollowUp)
}

impl OutboxEntry {
    fn is_queued_chip(&self) -> bool {
        is_queued_kind(&self.kind)
            && self.echoed_as.is_none()
            && !matches!(self.state, SendState::Failed { .. })
    }
}

impl Store {
    // ------------------------------------------------------------ reads

    /// The directory to pass with a call about `id` (the `directory` hint):
    /// the catalog row's, else the resident transcript's. A just-created
    /// session is known here before any list indexes it.
    pub fn session_directory(&self, id: &str) -> Option<String> {
        self.catalog
            .get(id)
            .map(|e| e.directory.clone())
            .or_else(|| self.transcripts.get(id).map(|t| t.directory.clone()))
            .filter(|d| !d.is_empty())
    }

    /// A delete for `id` is in flight (its row is hidden).
    pub fn is_deleting(&self, id: &str) -> bool {
        self.ops.deleting.contains_key(id)
    }

    /// `canAbort`: an agent turn (not an extension command) is running.
    pub fn can_abort(&self, id: &str) -> bool {
        self.transcripts
            .get(id)
            .is_some_and(|t| crate::routing::can_abort(t.lifecycle()))
    }

    /// Queue chips for a session (see [`QueuedChips`]).
    pub fn queued_chips(&self, id: &str) -> QueuedChips {
        let depth = self
            .transcripts
            .get(id)
            .map(|t| t.queue())
            .unwrap_or_default();
        let items: Vec<QueuedItem> = self
            .outbox
            .iter()
            .filter(|e| e.session_id == id && e.is_queued_chip())
            .map(|e| QueuedItem {
                operation_id: e.operation_id.clone(),
                kind: e.kind.clone(),
                text: e.text.clone(),
                state: e.state.clone(),
            })
            .collect();
        let local = |kind: &SendKind| items.iter().filter(|i| i.kind == *kind).count() as u32;
        QueuedChips {
            steering: depth.steering.max(local(&SendKind::Steer)),
            follow_up: depth.follow_up.max(local(&SendKind::FollowUp)),
            items,
        }
    }

    // ----------------------------------------------------------- create

    /// Commit a `POST /sessions` response: a resident, empty (per the
    /// response) transcript and a catalog row, selected at once when
    /// `select`. The row survives a list that started before the create and
    /// omits it, until a list contains it. Call [`Store::session_directory`]
    /// for the directory hint on the first calls about the new id.
    pub fn commit_created(
        &mut self,
        detail: &SessionDetailResponse,
        select: bool,
    ) -> Result<Changes, Rejected> {
        let mut changes = self.apply_detail(detail)?;
        let id = detail.session.id.as_str();
        self.ops.local_rows.insert(id.to_owned());
        self.catalog
            .list_status
            .entry(detail.session.directory.clone())
            .or_default();
        if select {
            self.select(Some(id));
        }
        changes.catalog_changed = true;
        Ok(changes)
    }

    // ----------------------------------------------------------- rename

    /// Optimistically retitle. The caller PATCHes `ticket.title` and reports
    /// with [`Store::on_rename_result`].
    pub fn begin_rename(
        &mut self,
        id: &str,
        title: &str,
    ) -> Result<(RenameTicket, Changes), SessionOpRefused> {
        self.check_operable(id)?;
        let title = title.trim();
        if title.is_empty() {
            return Err(SessionOpRefused::InvalidTitle);
        }
        let revision = self.ops.bump();
        let entry = self.catalog.by_id.get_mut(id).expect("checked");
        let previous = match self.ops.titles.get(id) {
            Some(shadow) if !shadow.authoritative => shadow.previous.clone(),
            _ => entry.title.clone(),
        };
        let mut changes = Changes::default();
        if entry.title.as_deref() != Some(title) {
            entry.title = Some(title.to_owned());
            changes.catalog_changed = true;
        }
        self.ops.titles.insert(
            id.to_owned(),
            TitleShadow {
                previous,
                optimistic: title.to_owned(),
                revision,
                authoritative: false,
            },
        );
        self.ops.title_mutated.insert(id.to_owned(), revision);
        Ok((
            RenameTicket {
                session_id: id.to_owned(),
                title: title.to_owned(),
                revision,
            },
            changes,
        ))
    }

    /// The PATCH finished. Success keeps the title (the event or list will
    /// confirm it); failure restores the previous one unless a newer rename
    /// or an authoritative title got there first.
    pub fn on_rename_result(
        &mut self,
        ticket: &RenameTicket,
        result: Result<(), LoadError>,
    ) -> Changes {
        let mut changes = Changes::default();
        let id = ticket.session_id.as_str();
        let Some(shadow) = self.ops.titles.get(id) else {
            return changes;
        };
        if shadow.revision != ticket.revision {
            return changes; // a newer rename owns the shadow
        }
        let shadow = self.ops.titles.remove(id).expect("present");
        if result.is_err()
            && !shadow.authoritative
            && let Some(entry) = self.catalog.by_id.get_mut(id)
            && entry.title.as_deref() == Some(shadow.optimistic.as_str())
        {
            entry.title = shadow.previous;
            changes.catalog_changed = true;
            let revision = self.ops.bump();
            self.ops.title_mutated.insert(id.to_owned(), revision);
        }
        changes
    }

    // ---------------------------------------------------------- archive

    /// Optimistically (un)archive. The caller POSTs
    /// `archive_session(id, ticket.archived, ticket.directory)` and reports
    /// with [`Store::on_archive_result`].
    pub fn begin_archive(
        &mut self,
        id: &str,
        archived: bool,
    ) -> Result<(ArchiveTicket, Changes), SessionOpRefused> {
        self.check_operable(id)?;
        let revision = self.ops.bump();
        let entry = self.catalog.by_id.get_mut(id).expect("checked");
        let previous = match self.ops.archives.get(id) {
            Some(shadow) if !shadow.authoritative => shadow.previous,
            _ => entry.archived,
        };
        let mut changes = Changes::default();
        // Archive state is not activity: `updated_at` is untouched.
        if entry.archived != archived {
            entry.archived = archived;
            changes.catalog_changed = true;
        }
        let directory = Some(entry.directory.clone()).filter(|d| !d.is_empty());
        self.ops.archives.insert(
            id.to_owned(),
            ArchiveShadow {
                previous,
                optimistic: archived,
                revision,
                authoritative: false,
            },
        );
        self.ops.archived_mutated.insert(id.to_owned(), revision);
        Ok((
            ArchiveTicket {
                session_id: id.to_owned(),
                archived,
                directory,
                revision,
            },
            changes,
        ))
    }

    /// The archive POST finished; failure rolls back only for the newest
    /// write and only while the server has not spoken.
    pub fn on_archive_result(
        &mut self,
        ticket: &ArchiveTicket,
        result: Result<(), LoadError>,
    ) -> Changes {
        self.finish_archive(&ticket.session_id, ticket.revision, result.is_err())
    }

    fn finish_archive(&mut self, id: &str, revision: u64, failed: bool) -> Changes {
        let mut changes = Changes::default();
        let Some(shadow) = self.ops.archives.get(id) else {
            return changes;
        };
        if shadow.revision != revision {
            return changes;
        }
        let shadow = self.ops.archives.remove(id).expect("present");
        if failed
            && !shadow.authoritative
            && let Some(entry) = self.catalog.by_id.get_mut(id)
            && entry.archived == shadow.optimistic
        {
            entry.archived = shadow.previous;
            changes.catalog_changed = true;
            let next = self.ops.bump();
            self.ops.archived_mutated.insert(id.to_owned(), next);
        }
        changes
    }

    /// A send to an archived session clears the mark (the server does the
    /// same when it accepts). Called by `begin_send`.
    pub(crate) fn unarchive_for_send(&mut self, id: &str, operation_id: &str) -> bool {
        if !self.catalog.get(id).is_some_and(|e| e.archived) {
            return false;
        }
        let Ok((ticket, _)) = self.begin_archive(id, false) else {
            return false;
        };
        self.ops
            .send_unarchive
            .insert(operation_id.to_owned(), (id.to_owned(), ticket.revision));
        true
    }

    /// The send's POST ended. A definite rejection puts the mark back, an
    /// unconfirmed outcome re-lists the directory so the server decides,
    /// acceptance keeps the cleared mark.
    pub(crate) fn finish_send_unarchive(
        &mut self,
        operation_id: &str,
        rejected: bool,
        unconfirmed: bool,
        changes: &mut Changes,
    ) {
        let Some((id, revision)) = self.ops.send_unarchive.remove(operation_id) else {
            return;
        };
        let directory = self.session_directory(&id);
        if unconfirmed {
            // Drop our shadow without rolling back; the list decides.
            if self
                .ops
                .archives
                .get(&id)
                .is_some_and(|s| s.revision == revision)
            {
                self.ops.archives.remove(&id);
            }
            if let Some(directory) = directory
                && !changes.relist_directories.contains(&directory)
            {
                changes.relist_directories.push(directory);
            }
            return;
        }
        changes.merge(self.finish_archive(&id, revision, rejected));
    }

    // ----------------------------------------------------------- delete

    /// Hide the row while the DELETE runs. The caller sends
    /// `delete_session(id, ticket.directory)` (404 counts as success) and
    /// reports with [`Store::on_delete_result`].
    pub fn begin_delete(&mut self, id: &str) -> Result<(DeleteTicket, Changes), SessionOpRefused> {
        self.check_operable(id)?;
        let revision = self.ops.bump();
        let directory = self.session_directory(id);
        self.ops.deleting.insert(id.to_owned(), revision);
        let changes = Changes {
            catalog_changed: self.catalog.hidden.insert(id.to_owned()),
            ..Changes::default()
        };
        Ok((
            DeleteTicket {
                session_id: id.to_owned(),
                directory,
                revision,
            },
            changes,
        ))
    }

    /// Success commits the deletion (tombstone first, then row, transcript,
    /// outbox and selection; `Changes::deleted` lists it). Failure shows the
    /// row again, unless a `session.deleted` event already removed it.
    pub fn on_delete_result(
        &mut self,
        ticket: &DeleteTicket,
        result: Result<(), LoadError>,
    ) -> Changes {
        let id = ticket.session_id.as_str();
        if result.is_ok() {
            return self.commit_deletion(id);
        }
        let mut changes = Changes::default();
        if self.ops.deleting.get(id) == Some(&ticket.revision) {
            self.ops.deleting.remove(id);
            changes.catalog_changed = self.catalog.hidden.remove(id);
        }
        changes
    }

    fn check_operable(&self, id: &str) -> Result<(), SessionOpRefused> {
        if self.tombstones.contains(id) {
            return Err(SessionOpRefused::Deleted);
        }
        if self.ops.deleting.contains_key(id) {
            return Err(SessionOpRefused::Deleting);
        }
        if !self.catalog.by_id.contains_key(id) {
            return Err(SessionOpRefused::Unknown);
        }
        Ok(())
    }
}
