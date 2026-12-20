//! Store operations around the stream: hydration commits
//! (`commitHydratedSession`), history paging (`loadOlderMessages`), verified
//! epoch changes (`resetForEpochChange`), the recovery queue
//! (`queueSyncRecovery`), deletion (`commitDeletion`), idle eviction
//! (`evictIdleTranscripts`) and directory lists.

use pc_protocol::ErrorCode;
use pc_protocol::enums::LifecycleState;
use pc_protocol::rest::{SessionDetailResponse, SessionListResponse, SessionMessagesResponse};

use crate::catalog::{ListStatus, PendingInput};
use crate::changes::{Changes, Outcome};
use crate::hydrate::{merge_hydrated, merge_older_page, transcript_from_detail};
use crate::model::Lifecycle;
use crate::outbox::SendState;
use crate::store::{EVICTION_SOFT_CAP, Hydration, MAX_RECOVERY_IN_FLIGHT, Store, StreamEpoch};

/// Why a fetched detail or page was not committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejected {
    Tombstoned,
    /// Stamped with a retired or foreign epoch.
    StaleEpoch {
        expected: String,
        got: String,
    },
    /// No epoch while one is established (and not a read-only disk read).
    Unstamped,
    /// The page no longer matches the resident transcript (cursor moved,
    /// evicted, navigated).
    StalePage,
}

/// A failed `getSession`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadError {
    pub code: Option<ErrorCode>,
    pub message: String,
    /// The server's reason code (why a sandbox is unavailable).
    pub reason: Option<String>,
}

impl Store {
    /// Mark a hydration as started. Returns false when one is already in
    /// flight (share it) or the session is deleted.
    pub fn begin_hydrate(&mut self, id: &str) -> bool {
        if self.tombstones.contains(id) || self.hydration(id) == Hydration::Loading {
            return false;
        }
        self.hydration.insert(id.to_owned(), Hydration::Loading);
        true
    }

    fn check_epoch(
        &mut self,
        epoch: Option<&str>,
        stream: Option<&str>,
        read_only: bool,
    ) -> Result<(), Rejected> {
        if let Some(stream) = stream.filter(|s| *s != "main") {
            return match (self.project_epochs.get(stream), epoch) {
                (Some(known), Some(got)) if known != got => Err(Rejected::StaleEpoch {
                    expected: known.clone(),
                    got: got.to_owned(),
                }),
                (None, Some(got)) => {
                    self.project_epochs
                        .insert(stream.to_owned(), got.to_owned());
                    Ok(())
                }
                (_, None) if !read_only => Err(Rejected::Unstamped),
                _ => Ok(()),
            };
        }
        match (&self.epoch, epoch) {
            (StreamEpoch::Established(expected), Some(got)) if expected != got => {
                Err(Rejected::StaleEpoch {
                    expected: expected.clone(),
                    got: got.to_owned(),
                })
            }
            (StreamEpoch::Established(_), None) if !read_only => Err(Rejected::Unstamped),
            (StreamEpoch::Unknown, Some(got)) => {
                self.epoch = StreamEpoch::Established(got.to_owned());
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Commit a session detail (`getSession`, create, reconnect, recovery).
    /// Live or newer resident state overlays the fetch; a settled fetch at or
    /// past the local cursor wins. Optimistic sends are kept.
    pub fn apply_detail(&mut self, detail: &SessionDetailResponse) -> Result<Changes, Rejected> {
        let id = detail.session.id.clone();
        if self.tombstones.contains(&id) {
            self.finish_recovery(&id);
            return Err(Rejected::Tombstoned);
        }
        let read_only = detail.read_only == Some(true);
        self.check_epoch(
            detail.stream_epoch.as_deref(),
            detail.stream.as_deref(),
            read_only,
        )?;
        if let Some(stream) = detail
            .stream
            .as_deref()
            .filter(|s| *s != "main" && !read_only)
        {
            self.project_sessions.insert(id.clone(), stream.to_owned());
        }
        let now = self.now();
        let fetched = transcript_from_detail(detail, now);
        let local_send = self.local_send_pending(&id);
        let mut session = match self.transcripts.remove(&id) {
            Some(existing) => merge_hydrated(fetched, &existing, local_send),
            None => fetched,
        };
        if session.last_sequence >= 0 {
            let cursor = self.cursors.entry(id.clone()).or_insert(0);
            *cursor = (*cursor).max(session.last_sequence as u64);
        }
        session.mark_all();
        self.transcripts.insert(id.clone(), session);
        self.overlay_outbox(&id);
        self.hydration.insert(id.clone(), Hydration::Resident);
        self.touch(&id);
        self.finish_recovery(&id);

        // `commitHydratedSession`: adopt the server start of a running turn, then
        // observe it active (a no-op when a start is already tracked).
        if self.transcripts[&id].lifecycle.is_active() {
            let now = self.now();
            if let Some(start) = detail.run_started_at
                && matches!(
                    detail.lifecycle,
                    LifecycleState::Busy | LifecycleState::Retry
                )
            {
                self.timing.adopt_server(&id, start, detail.server_now, now);
            }
            self.timing.observe_active(&id, now);
        }

        let mut changes = Changes::default();
        self.collect(&id, &mut changes);
        let t = &self.transcripts[&id];
        let known = self.catalog.get(&id).is_some();
        let entry = self.catalog.upsert_stub(&id, &detail.session.directory);
        let before = entry.clone();
        if known {
            // `applyDetailMessageCount`: a detail backfills the count only. Its record can
            // omit the title (the live daemon's), which must not erase the listed one.
            if detail.session.message_count.is_some() {
                entry.message_count = detail.session.message_count;
            }
        } else {
            entry.adopt_session(&detail.session);
        }
        // A fetch cannot undo an in-flight optimistic rename or archive.
        self.ops.overlay(entry);
        entry.lifecycle = t.lifecycle.clone();
        if let Some(input) = &detail.extras.input_state {
            entry.pending_input = PendingInput::from_wire(input.pending.as_ref());
        }
        changes.catalog_changed = *entry != before;
        Ok(changes)
    }

    /// Record a failed `getSession`. `INVALID_SESSION` is an authoritative
    /// deletion; anything else keeps the resident transcript and cursor.
    pub fn on_detail_failed(&mut self, id: &str, error: LoadError) -> Changes {
        self.recovery_in_flight.remove(id);
        if error.code == Some(ErrorCode::InvalidSession) {
            self.recovery.retain(|r| r != id);
            return self.commit_deletion(id);
        }
        self.hydration.insert(
            id.to_owned(),
            Hydration::Failed {
                error: error.message,
                code: error.code,
                reason: error.reason,
            },
        );
        Changes::default()
    }

    /// The `?before=` cursor for the next older page, if any.
    pub fn older_cursor(&self, id: &str) -> Option<String> {
        match self.transcripts.get(id)?.older() {
            crate::transcript::OlderPages::More { cursor } => Some(cursor.clone()),
            crate::transcript::OlderPages::Complete => None,
        }
    }

    /// Prepend an older page fetched with `expected_cursor`.
    pub fn apply_older_page(
        &mut self,
        id: &str,
        expected_cursor: &str,
        page: &SessionMessagesResponse,
    ) -> Result<Changes, Rejected> {
        if self.tombstones.contains(id) {
            return Err(Rejected::Tombstoned);
        }
        if page.session.id != id || self.older_cursor(id).as_deref() != Some(expected_cursor) {
            return Err(Rejected::StalePage);
        }
        let now = self.now();
        let t = self.transcripts.get_mut(id).ok_or(Rejected::StalePage)?;
        merge_older_page(t, page, now);
        self.touch(id);
        let mut changes = Changes::default();
        self.collect(id, &mut changes);
        Ok(changes)
    }

    /// A health-verified daemon restart: the old sequence space is gone.
    /// Resident transcripts and cursors reset; the catalog, selection and
    /// unechoed sends survive. Returns the sessions to re-hydrate.
    pub fn on_epoch_changed(&mut self, epoch: &str) -> Changes {
        let mut changes = Changes {
            resync: true,
            ..Changes::default()
        };
        if self.epoch.as_str() == Some(epoch) {
            changes.resync = false;
            return changes;
        }
        let residents = self.recovery_order(self.transcripts.keys().cloned());
        self.epoch = StreamEpoch::Established(epoch.to_owned());
        self.transcripts.clear();
        self.cursors.clear();
        self.lifecycle_sequence.clear();
        self.project_epochs.clear();
        self.project_sessions.clear();
        self.project_cursor = None;
        self.recovery_in_flight.clear();
        for state in self.hydration.values_mut() {
            *state = Hydration::NotLoaded;
        }
        let pending: Vec<String> = self
            .outbox
            .iter()
            .filter(|e| e.is_in_flight())
            .map(|e| e.session_id.clone())
            .collect();
        for entry in self.catalog.by_id.values_mut() {
            if entry.lifecycle.is_active() && !pending.contains(&entry.id) {
                entry.lifecycle = Lifecycle::Idle;
                self.timing.remove(&entry.id);
            }
            entry.pending_input = PendingInput::Unknown;
        }
        // A send accepted by the retired daemon can no longer be confirmed
        // by its echo; its receipt is bound to the old epoch.
        for entry in &mut self.outbox {
            if entry.echoed_as.is_none() && entry.state == SendState::Pending {
                entry.state = SendState::Unconfirmed {
                    reason: "stream epoch changed".into(),
                };
            }
        }
        changes.catalog_changed = true;
        changes.dropped.clone_from(&residents);
        changes.needs_rehydrate.clone_from(&residents);
        self.queue_recovery(residents);
        changes
    }

    /// Selected first, then most recently used.
    pub(crate) fn recovery_order(&self, ids: impl Iterator<Item = String>) -> Vec<String> {
        let mut ids: Vec<String> = ids.collect();
        ids.sort_by_key(|id| {
            let selected = self.selected.as_deref() == Some(id.as_str());
            (
                !selected,
                std::cmp::Reverse(self.access.get(id).copied().unwrap_or(0)),
            )
        });
        ids
    }

    pub(crate) fn queue_recovery(&mut self, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            if !self.recovery.contains(&id) && !self.tombstones.contains(&id) {
                self.recovery.push(id);
            }
        }
        let queued = std::mem::take(&mut self.recovery);
        let order = self.recovery_order(queued.into_iter());
        self.recovery = order;
    }

    fn finish_recovery(&mut self, id: &str) {
        self.recovery.retain(|r| r != id);
        self.recovery_in_flight.remove(id);
    }

    /// Outstanding recovery obligations, in priority order.
    pub fn recovery_queue(&self) -> &[String] {
        &self.recovery
    }

    /// Claim the next recovery hydrations (at most two in flight; the
    /// selected session first). The caller fetches each and commits with
    /// `apply_detail` or `on_detail_failed`; a failure keeps the obligation.
    pub fn next_rehydrations(&mut self) -> Vec<String> {
        let mut claimed = Vec::new();
        let order = self.recovery_order(self.recovery.iter().cloned());
        for id in order {
            if self.recovery_in_flight.len() >= MAX_RECOVERY_IN_FLIGHT {
                break;
            }
            if self.recovery_in_flight.contains(&id) {
                continue;
            }
            self.recovery_in_flight.insert(id.clone());
            self.hydration.insert(id.clone(), Hydration::Loading);
            claimed.push(id);
        }
        claimed
    }

    /// Authoritative deletion (event, local remove, `INVALID_SESSION`).
    /// Idempotent; the tombstone lands first.
    pub fn commit_deletion(&mut self, id: &str) -> Changes {
        let mut changes = Changes::default();
        let was_deleted = self.tombstones.contains(id);
        self.tombstones.insert(id);
        let had_transcript = self.transcripts.remove(id).is_some();
        changes.catalog_changed = self.catalog.remove(id);
        self.hydration.remove(id);
        self.access.remove(id);
        self.recovery.retain(|r| r != id);
        self.recovery_in_flight.remove(id);
        self.outbox.retain(|e| e.session_id != id);
        self.ops.forget(id);
        self.timing.remove(id);
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
        }
        if !was_deleted || had_transcript || changes.catalog_changed {
            changes.deleted.push(id.to_owned());
        }
        changes
    }

    /// `session.moved`: drop this session's transcript, cursor and hydration
    /// and refetch it from its new owner. A busy row settles unless this
    /// client is sending.
    pub(crate) fn reset_moved_session(&mut self, id: &str) -> Changes {
        let mut changes = Changes::default();
        if self.tombstones.contains(id) {
            return Changes::rejected(Outcome::Tombstoned);
        }
        if self.transcripts.remove(id).is_some() {
            changes.dropped.push(id.to_owned());
        }
        self.cursors.remove(id);
        self.lifecycle_sequence.remove(id);
        self.project_sessions.remove(id);
        self.hydration.insert(id.to_owned(), Hydration::NotLoaded);
        let sending = self.local_send_pending(id);
        if let Some(entry) = self.catalog.by_id.get_mut(id) {
            if entry.lifecycle.is_active() && !sending {
                entry.lifecycle = Lifecycle::Idle;
                self.timing.remove(id);
            }
            entry.pending_input = PendingInput::Unknown;
            changes.catalog_changed = true;
        }
        changes.push_rehydrate(id);
        self.queue_recovery([id.to_owned()]);
        changes
    }

    /// Drop the longest-idle transcripts beyond the soft cap. Never evicts
    /// the selected, busy/retry, sending, waiting-for-input, dialog or
    /// open-surface sessions. Cursors are kept so a later restore resumes.
    /// Run deferred (after a commit), never on the hydrate path.
    pub fn evict_idle(&mut self) -> Changes {
        let mut changes = Changes::default();
        if self.transcripts.len() <= EVICTION_SOFT_CAP {
            return changes;
        }
        let mut candidates: Vec<(u64, String)> = self
            .transcripts
            .iter()
            .filter(|(id, t)| {
                self.selected.as_deref() != Some(id.as_str())
                    && !t.lifecycle.is_active()
                    && !self.local_send_pending(id)
                    && t.ext.dialogs.is_empty()
                    && t.ext.surfaces.is_empty()
                    && !self.outbox.iter().any(|e| e.session_id == **id)
                    && !matches!(
                        self.catalog.get(id).map(|e| &e.pending_input),
                        Some(PendingInput::Waiting(_))
                    )
            })
            .map(|(id, _)| (self.access.get(id).copied().unwrap_or(0), id.clone()))
            .collect();
        candidates.sort();
        let mut excess = self.transcripts.len() - EVICTION_SOFT_CAP;
        for (_, id) in candidates {
            if excess == 0 {
                break;
            }
            self.transcripts.remove(&id);
            self.hydration.insert(id.clone(), Hydration::NotLoaded);
            changes.dropped.push(id);
            excess -= 1;
        }
        changes
    }

    /// A directory list started.
    pub fn begin_list(&mut self, directory: &str) {
        self.ops.begin_list(directory);
        self.catalog
            .list_status
            .insert(directory.to_owned(), ListStatus::Loading);
    }

    /// A failed list keeps prior rows; failure is not empty success.
    pub fn on_list_failed(&mut self, directory: &str, error: &str) -> Changes {
        self.ops.abandon_list(directory);
        self.catalog.list_status.insert(
            directory.to_owned(),
            ListStatus::Failed {
                error: error.to_owned(),
            },
        );
        Changes {
            catalog_changed: true,
            ..Changes::default()
        }
    }

    /// Commit a successful directory list. Deleted ids stay deleted; a row's
    /// `live` lifecycle is adopted only when it is stamped with the current
    /// epoch, is not older than the newest lifecycle event this client
    /// applied, and no local send is in flight.
    pub fn apply_list(&mut self, directory: &str, list: &SessionListResponse) -> Changes {
        let epoch_ok = match (&self.epoch, list.stream_epoch.as_deref()) {
            (StreamEpoch::Established(expected), Some(got)) => expected == got,
            (StreamEpoch::Established(_), None) => false,
            (StreamEpoch::Unknown, _) => true,
        };
        let tombstones = &self.tombstones;
        let lifecycle_sequence = &self.lifecycle_sequence;
        let cursors = &self.cursors;
        let sending: Vec<String> = self
            .outbox
            .iter()
            .filter(|e| e.is_in_flight())
            .map(|e| e.session_id.clone())
            .collect();
        let transcripts = &self.transcripts;
        let started = self.ops.take_list_start(directory);
        let ops = &self.ops;
        self.catalog.apply_list(
            directory,
            &list.sessions,
            |id| tombstones.contains(id),
            |item| {
                let Some(live) = &item.live else { return false };
                let id = &item.session.id;
                let floor = lifecycle_sequence.get(id).copied().unwrap_or(0);
                let resident_floor = if transcripts.contains_key(id) {
                    cursors.get(id).copied().unwrap_or(0)
                } else {
                    0
                };
                epoch_ok
                    && !sending.contains(id)
                    && live.sequence >= floor
                    && live.sequence >= resident_floor
            },
            |entry| {
                transcripts
                    .get(&entry.id)
                    .is_some_and(|t| t.lifecycle.is_active())
                    || sending.contains(&entry.id)
                    || ops.is_local_row(&entry.id)
            },
            |id| ops.preserve(id, started),
        );
        let now = self.now();
        for item in &list.sessions {
            self.ops.list_covered(&item.session.id, started);
            // Adopt a listed live start only when the row took that lifecycle.
            let Some(live) = &item.live else { continue };
            let Some(start) = live.run_started_at else {
                continue;
            };
            if live.lifecycle == LifecycleState::Idle {
                continue;
            }
            if self
                .catalog
                .get(&item.session.id)
                .is_some_and(|e| e.lifecycle.state() == live.lifecycle)
            {
                self.timing
                    .adopt_server(&item.session.id, start, live.server_now, now);
            }
        }
        Changes {
            catalog_changed: true,
            ..Changes::default()
        }
    }
}
