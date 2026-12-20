//! The session store: per-session sequence cursors, epoch guard, tombstones,
//! resident transcripts and the catalog. Port of the event half of
//! `PiSessionStore.commitEvents` (`apps/pi-session-store.ts`) and the
//! sequencing in `applyPiEvent` (`lib/pi/event-reducer.ts`).
//!
//! Hydration, epoch reset, recovery and eviction live in `lifecycle.rs`;
//! sends in `outbox.rs`.

use std::collections::{HashMap, HashSet, VecDeque};

use pc_protocol::enums::LifecycleState;
use pc_protocol::{DeltaEvent, DeltaKind, Event, EventEnvelope, StreamItem};

use crate::activity_timing::ActivityTiming;
use crate::catalog::{Catalog, PendingInput};
use crate::changes::{Changes, Outcome, SessionChange};
use crate::model::{Ms, PartKind};
use crate::outbox::OutboxEntry;
use crate::session_ops::SessionOps;
use crate::transcript::Transcript;
use crate::{events, reducer};

/// Tombstones kept (`MAX_DELETED_SESSION_TOMBSTONES`).
pub const MAX_TOMBSTONES: usize = 4096;
/// Idle transcripts kept before eviction (`PI_TRANSCRIPT_EVICTION_SOFT_CAP`).
pub const EVICTION_SOFT_CAP: usize = 16;
/// Recovery hydrations in flight at once.
pub const MAX_RECOVERY_IN_FLIGHT: usize = 2;

/// The main daemon lifetime this store's cursors belong to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StreamEpoch {
    /// Nothing established yet (first attach, or an older server).
    #[default]
    Unknown,
    Established(String),
}

impl StreamEpoch {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Unknown => None,
            Self::Established(epoch) => Some(epoch),
        }
    }
}

/// Transcript hydration state per session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Hydration {
    #[default]
    NotLoaded,
    /// A `getSession` is in flight.
    Loading,
    /// The transcript is resident and authoritative.
    Resident,
    /// The last load failed. A resident transcript (if any) is kept as it
    /// was; failure never reads as an empty transcript.
    Failed {
        error: String,
        /// The server's error code (`SESSION_IN_USE`, `SANDBOX_UNAVAILABLE`, ...), when it sent one.
        code: Option<pc_protocol::enums::ErrorCode>,
        /// The server's reason code, for `SANDBOX_UNAVAILABLE`.
        reason: Option<String>,
    },
}

/// Where to resume the event stream (`streamCursor`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReconnectCursor {
    /// `?fromSequence=`: the highest sequence this client applied for a main
    /// daemon session (not a snapshot's `lastSequence`, which is the global
    /// head and would skip other sessions' gap events).
    pub from_sequence: Option<u64>,
    pub stream_epoch: Option<String>,
    /// Newest opaque project-daemon cursor (`?cursor=`).
    pub project_cursor: Option<String>,
}

/// Ordered, bounded deletion tombstones.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tombstones {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Tombstones {
    pub fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    pub fn insert(&mut self, id: &str) {
        if !self.set.insert(id.to_owned()) {
            return;
        }
        self.order.push_back(id.to_owned());
        while self.order.len() > MAX_TOMBSTONES {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }
}

/// Envelope fields every frame carries.
struct Header<'a> {
    sequence: u64,
    session_id: &'a str,
    directory: &'a str,
    stream_epoch: Option<&'a str>,
    stream: Option<&'a str>,
    cursor: Option<&'a str>,
    draft: bool,
}

pub struct Store {
    pub(crate) clock: Box<dyn Fn() -> Ms + Send>,
    pub(crate) epoch: StreamEpoch,
    /// Project daemon id -> its epoch.
    pub(crate) project_epochs: HashMap<String, String>,
    /// Sessions numbered by a project daemon (excluded from the main cursor).
    pub(crate) project_sessions: HashMap<String, String>,
    pub(crate) project_cursor: Option<String>,
    /// Last accepted sequence per session. Survives eviction.
    pub(crate) cursors: HashMap<String, u64>,
    /// Sequence of the newest lifecycle-bearing event per session.
    pub(crate) lifecycle_sequence: HashMap<String, u64>,
    pub(crate) transcripts: HashMap<String, Transcript>,
    pub(crate) hydration: HashMap<String, Hydration>,
    pub(crate) catalog: Catalog,
    pub(crate) tombstones: Tombstones,
    pub(crate) outbox: Vec<OutboxEntry>,
    pub(crate) selected: Option<String>,
    pub(crate) access: HashMap<String, u64>,
    pub(crate) access_clock: u64,
    /// Sessions to re-hydrate after a resync or epoch change.
    pub(crate) recovery: Vec<String>,
    pub(crate) recovery_in_flight: HashSet<String>,
    /// Unconfirmed local session mutations (`session_ops.rs`).
    pub(crate) ops: SessionOps,
    /// Per-session turn timing (`activity_timing.rs`).
    pub(crate) timing: ActivityTiming,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("epoch", &self.epoch)
            .field("transcripts", &self.transcripts.len())
            .field("catalog", &self.catalog.by_id.len())
            .field("outbox", &self.outbox.len())
            .finish_non_exhaustive()
    }
}

fn system_now() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Store {
    pub fn new() -> Self {
        Self::with_clock(system_now)
    }

    /// A store with an injected wall clock (tests, replay).
    pub fn with_clock(clock: impl Fn() -> Ms + Send + 'static) -> Self {
        let loaded_at = clock();
        Self {
            clock: Box::new(clock),
            epoch: StreamEpoch::Unknown,
            project_epochs: HashMap::new(),
            project_sessions: HashMap::new(),
            project_cursor: None,
            cursors: HashMap::new(),
            lifecycle_sequence: HashMap::new(),
            transcripts: HashMap::new(),
            hydration: HashMap::new(),
            catalog: Catalog::default(),
            tombstones: Tombstones::default(),
            outbox: Vec::new(),
            selected: None,
            access: HashMap::new(),
            access_clock: 0,
            recovery: Vec::new(),
            recovery_in_flight: HashSet::new(),
            ops: SessionOps::default(),
            timing: ActivityTiming::new(loaded_at),
        }
    }

    pub(crate) fn now(&self) -> Ms {
        (self.clock)()
    }

    // ------------------------------------------------------------ reads

    pub fn epoch(&self) -> &StreamEpoch {
        &self.epoch
    }
    pub fn transcript(&self, id: &str) -> Option<&Transcript> {
        self.transcripts.get(id)
    }
    pub fn resident_ids(&self) -> impl Iterator<Item = &str> {
        self.transcripts.keys().map(String::as_str)
    }
    pub fn hydration(&self, id: &str) -> Hydration {
        self.hydration.get(id).cloned().unwrap_or_default()
    }
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }
    pub fn cursor(&self, id: &str) -> Option<u64> {
        self.cursors.get(id).copied()
    }
    pub fn is_deleted(&self, id: &str) -> bool {
        self.tombstones.contains(id)
    }
    pub fn tombstone_count(&self) -> usize {
        self.tombstones.len()
    }
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// `streamCursor()` plus the epoch it belongs to.
    pub fn cursor_for_reconnect(&self) -> ReconnectCursor {
        let Some(epoch) = self.epoch.as_str() else {
            return ReconnectCursor {
                project_cursor: self.project_cursor.clone(),
                ..Default::default()
            };
        };
        let from_sequence = self
            .cursors
            .iter()
            .filter(|(id, _)| !self.project_sessions.contains_key(*id))
            .map(|(_, &sequence)| sequence)
            .max();
        ReconnectCursor {
            from_sequence,
            stream_epoch: Some(epoch.to_owned()),
            project_cursor: self.project_cursor.clone(),
        }
    }

    /// Adopt the epoch from an authoritative health probe at first attach.
    /// A different established epoch must go through `on_epoch_changed`.
    pub fn establish_epoch(&mut self, epoch: &str) -> bool {
        match &self.epoch {
            StreamEpoch::Unknown => {
                self.epoch = StreamEpoch::Established(epoch.to_owned());
                true
            }
            StreamEpoch::Established(current) => current == epoch,
        }
    }

    /// Point the selection at a session. A deleted session cannot be selected.
    pub fn select(&mut self, id: Option<&str>) -> bool {
        if id.is_some_and(|id| self.tombstones.contains(id)) {
            return false;
        }
        self.selected = id.map(str::to_owned);
        if let Some(id) = id {
            self.touch(id);
        }
        true
    }

    pub(crate) fn touch(&mut self, id: &str) {
        self.access_clock += 1;
        self.access.insert(id.to_owned(), self.access_clock);
    }

    // ------------------------------------------------------------ apply

    /// Apply one decoded stream item.
    pub fn apply(&mut self, item: &StreamItem<'_>) -> Changes {
        match item {
            StreamItem::Delta(delta) => self.apply_delta(delta),
            StreamItem::Event(envelope) => self.apply_event(envelope),
        }
    }

    /// Apply a batch in order, folding the changes.
    pub fn apply_all<'a>(&mut self, items: impl IntoIterator<Item = &'a EventEnvelope>) -> Changes {
        let mut changes = Changes::default();
        for envelope in items {
            changes.merge(self.apply_event(envelope));
        }
        changes
    }

    /// Fast path for `assistant.message.delta` / `assistant.thinking.delta`.
    pub fn apply_delta(&mut self, d: &DeltaEvent<'_>) -> Changes {
        let header = Header {
            sequence: d.sequence,
            session_id: &d.session_id,
            directory: &d.directory,
            stream_epoch: d.stream_epoch.as_deref(),
            stream: d.stream.as_deref(),
            cursor: d.cursor.as_deref(),
            draft: d.draft == Some(true),
        };
        if let Err(outcome) = self.accept(&header) {
            return Changes::rejected(outcome);
        }
        let mut changes = Changes::default();
        let t = self.transcript_for_event(&header, &mut changes);
        t.last_sequence = d.sequence as i64;
        let kind = if d.kind == DeltaKind::Text {
            PartKind::Text
        } else {
            PartKind::Thinking
        };
        if reducer::reduce_delta(
            t,
            kind,
            &d.message_id,
            d.part_id.as_deref(),
            d.content_index,
            &d.delta,
        ) {
            reducer::mark_output(t);
        }
        self.finish_event(&header, false, &mut changes);
        changes
    }

    /// Apply one full envelope.
    pub fn apply_event(&mut self, envelope: &EventEnvelope) -> Changes {
        let header = Header {
            sequence: envelope.sequence,
            session_id: &envelope.session_id,
            directory: &envelope.directory,
            stream_epoch: envelope.stream_epoch.as_deref(),
            stream: envelope.stream.as_deref(),
            cursor: envelope.cursor.as_deref(),
            draft: envelope.draft == Some(true),
        };
        // A server-made move notice carries no epoch or sequence: reset that
        // session alone and refetch it from its new owner.
        if let Event::SessionMoved(_) = envelope.event {
            return self.reset_moved_session(envelope.session_id.as_str());
        }
        if let Err(outcome) = self.accept(&header) {
            return Changes::rejected(outcome);
        }
        let mut changes = Changes::default();
        let id = header.session_id;
        match &envelope.event {
            Event::SessionDeleted(_) => {
                changes.merge(self.commit_deletion(id));
                return changes;
            }
            Event::SessionOpenUrl(request) => {
                changes.open_requests.push(request.clone());
                return changes;
            }
            Event::SessionArchive(p) => {
                self.ops.on_archive_event(id);
                if let Some(entry) = self.catalog.by_id.get(id)
                    && entry.archived != p.archived
                {
                    changes.relist_directories.push(entry.directory.clone());
                }
                return changes;
            }
            Event::SessionUpdated(p) => {
                self.ops.on_title_event(id);
                let entry = self.catalog.upsert_stub(id, header.directory);
                if entry.title.as_deref() != Some(p.title.as_str()) {
                    entry.title = Some(p.title.clone());
                    changes.catalog_changed = true;
                }
            }
            Event::SessionInput(p) => {
                let entry = self.catalog.upsert_stub(id, header.directory);
                let pending = PendingInput::from_wire(p.pending.as_ref());
                if entry.pending_input != pending {
                    entry.pending_input = pending;
                    changes.catalog_changed = true;
                }
            }
            _ => {}
        }
        let lifecycle_bearing = matches!(
            envelope.event,
            Event::SessionLifecycle(_)
                | Event::AssistantMessageStart(_)
                | Event::SessionError(_)
                | Event::SessionSnapshot(_)
                | Event::SessionInterrupted(_)
        );
        if lifecycle_bearing {
            self.lifecycle_sequence
                .insert(id.to_owned(), header.sequence);
        }
        if matches!(
            envelope.event,
            Event::SessionUpdated(_) | Event::SessionInput(_)
        ) {
            // Catalog-only: the transcript row keeps its references.
            if let Some(t) = self.transcripts.get_mut(id) {
                t.last_sequence = header.sequence as i64;
            }
            return changes;
        }
        if let Event::AssistantMessageStart(start) = &envelope.event
            && events::is_user_start(&envelope.event)
        {
            self.reconcile_echo(id, start);
        }
        // `lifecycleFromEvent`: only these stub a catalog row for an unlisted session. Other
        // events (an extension's controls published while the session starts) may carry the
        // server's default folder, so they must not decide where the row lives.
        if matches!(
            envelope.event,
            Event::SessionLifecycle(_) | Event::AssistantMessageStart(_) | Event::SessionError(_)
        ) && !self.catalog.by_id.contains_key(id)
        {
            self.catalog.upsert_stub(id, header.directory);
            changes.catalog_changed = true;
        }
        let now = self.now();
        let t = self.transcript_for_event(&header, &mut changes);
        t.last_sequence = header.sequence as i64;
        events::apply_event(t, &envelope.event, header.sequence, now);
        self.observe_timing(id, &envelope.event, now);
        if let Event::ExtensionCatalog(p) = &envelope.event {
            changes.push_catalog_reload(header.directory, *p);
        }
        if let Event::SessionSnapshot(snapshot) = &envelope.event {
            // A snapshot means the replay window could not cover the gap for
            // this session: force-hydrate it. `resync` widens that to every
            // resident session and directory.
            changes.push_rehydrate(id);
            self.queue_recovery([id.to_owned()]);
            if snapshot.snapshot.resync == Some(true) {
                changes.resync = true;
                let residents = self.recovery_order(self.transcripts.keys().cloned());
                for resident in &residents {
                    changes.push_rehydrate(resident);
                }
                self.queue_recovery(residents);
            }
        }
        self.finish_event(&header, lifecycle_bearing, &mut changes);
        changes
    }

    /// `observeActivity`: drive turn timing from the events that promote a
    /// session to active or settled.
    fn observe_timing(&mut self, id: &str, event: &Event, now: Ms) {
        let running =
            |state: &LifecycleState| matches!(state, LifecycleState::Busy | LifecycleState::Retry);
        match event {
            Event::SessionLifecycle(p) => {
                let is_running = running(&p.state);
                if is_running && let Some(start) = p.run_started_at {
                    self.timing.adopt_server(id, start, p.server_now, now);
                }
                self.promote_timing(id, is_running, now);
            }
            Event::SessionSnapshot(p) => {
                let s = &p.snapshot;
                let is_running = running(&s.lifecycle) || s.is_streaming;
                if is_running && let Some(start) = s.run_started_at {
                    self.timing.adopt_server(id, start, s.server_now, now);
                }
                self.promote_timing(id, is_running, now);
            }
            Event::AssistantMessageStart(_) => self.promote_timing(id, true, now),
            Event::SessionInterrupted(_) | Event::SessionError(_) => {
                self.promote_timing(id, false, now)
            }
            _ => {}
        }
    }

    fn promote_timing(&mut self, id: &str, active: bool, now: Ms) {
        if active {
            self.timing.observe_active(id, now);
        } else {
            self.timing.observe_settled(id, now);
        }
    }

    // ----------------------------------------------------- activity timing

    /// Client-epoch ms the running turn of `id` began (`useSessionActivityStartedAt`).
    /// Show elapsed as `now - started_at` while the row is busy/retry.
    pub fn activity_started_at(&self, id: &str) -> Option<Ms> {
        self.timing.started_at(id)
    }

    /// How long the last finished turn of `id` took (`useSessionSettledDurationMs`);
    /// memory only, cleared when a new turn starts.
    pub fn activity_settled_ms(&self, id: &str) -> Option<Ms> {
        self.timing.settled_ms(id)
    }

    /// Adopt a server run start from a source the store does not see itself
    /// (a stream-attach result). Events, details and lists already do this.
    pub fn adopt_run_timing(&mut self, id: &str, run_started_at: Ms, server_now: Option<Ms>) {
        let now = self.now();
        self.timing
            .adopt_server(id, run_started_at, server_now, now);
    }

    /// The payload to save for turn timing, or `None` to delete the saved
    /// copy. Stamps live turns as alive now. Save when
    /// [`Self::activity_persist_due`] is true and as the app backgrounds.
    pub fn export_persisted(&mut self) -> Option<String> {
        let now = self.now();
        self.timing.export(now)
    }

    /// Load a saved payload at startup, before live status arrives. Records
    /// are only adopted by active events within 90 s of store creation, and
    /// only if their liveness stamp was within 30 s of it.
    pub fn restore_persisted(&mut self, raw: &str) {
        let now = self.now();
        self.timing.restore(raw, now);
    }

    /// True once when the saved copy changed since the last call.
    pub fn activity_persist_due(&mut self) -> bool {
        self.timing.take_persist_due()
    }

    /// Drop a dialog this client answered, as React does after a successful
    /// `/extensions/respond`, without waiting for the daemon's
    /// `extension.dialog.dismiss` (which is then a no-op). Only that request
    /// id goes: a re-sent dialog under a new id still shows. A session that is
    /// not resident or has no such dialog changes nothing.
    pub fn dismiss_dialog(&mut self, session_id: &str, request_id: &str) -> Changes {
        let mut changes = Changes::default();
        let Some(t) = self.transcripts.get_mut(session_id) else {
            return changes;
        };
        if t.dismiss_dialog(request_id)
            && let Some(pending) = t.take_pending()
        {
            changes.sessions.push(SessionChange {
                session_id: session_id.to_owned(),
                dirty_from: pending.dirty_from,
                text_only: !pending.structural,
                version: t.version(),
                summary_version: t.summary_version(),
            });
        }
        changes
    }

    /// Sequence, epoch, draft and tombstone gate. Advances the cursor.
    fn accept(&mut self, h: &Header<'_>) -> Result<(), Outcome> {
        if h.draft {
            return Err(Outcome::Draft);
        }
        match h.stream.filter(|s| *s != "main") {
            Some(stream) => {
                if let Some(epoch) = h.stream_epoch {
                    match self.project_epochs.get(stream) {
                        Some(known) if known != epoch => {
                            return Err(Outcome::ForeignEpoch {
                                expected: known.clone(),
                                got: epoch.to_owned(),
                            });
                        }
                        Some(_) => {}
                        None => {
                            self.project_epochs
                                .insert(stream.to_owned(), epoch.to_owned());
                        }
                    }
                }
                self.project_sessions
                    .insert(h.session_id.to_owned(), stream.to_owned());
            }
            None => match (&self.epoch, h.stream_epoch) {
                (StreamEpoch::Established(expected), Some(got)) if expected != got => {
                    log::debug!("event #{} carries a foreign stream epoch", h.sequence);
                    return Err(Outcome::ForeignEpoch {
                        expected: expected.clone(),
                        got: got.to_owned(),
                    });
                }
                (StreamEpoch::Established(_), None) => return Err(Outcome::Unstamped),
                (StreamEpoch::Unknown, Some(got)) => {
                    self.epoch = StreamEpoch::Established(got.to_owned())
                }
                _ => {}
            },
        }
        if self.tombstones.contains(h.session_id) {
            return Err(Outcome::Tombstoned);
        }
        if self
            .cursors
            .get(h.session_id)
            .is_some_and(|&last| h.sequence <= last)
        {
            return Err(Outcome::Duplicate);
        }
        self.cursors.insert(h.session_id.to_owned(), h.sequence);
        if let Some(cursor) = h.cursor {
            self.project_cursor = Some(cursor.to_owned());
        }
        Ok(())
    }

    /// The transcript an event lands on, created as a skeleton if needed. A
    /// skeleton for a session this client held before (cursor retained,
    /// transcript evicted) asks for a restore.
    fn transcript_for_event(&mut self, h: &Header<'_>, changes: &mut Changes) -> &mut Transcript {
        let id = h.session_id;
        if !self.transcripts.contains_key(id) {
            let was_hydrated = self
                .hydration
                .get(id)
                .is_some_and(|s| *s != Hydration::NotLoaded)
                || self.access.contains_key(id);
            if was_hydrated {
                changes.push_rehydrate(id);
                // The caller claims restores from the recovery queue (`next_rehydrations`).
                self.queue_recovery([id.to_owned()]);
            }
            self.transcripts
                .insert(id.to_owned(), Transcript::new(id, h.directory));
        }
        self.transcripts.get_mut(id).expect("inserted above")
    }

    /// Collect the transcript change and mirror lifecycle into the catalog.
    fn finish_event(&mut self, h: &Header<'_>, lifecycle_bearing: bool, changes: &mut Changes) {
        let id = h.session_id;
        let resident = self.hydration.get(id) == Some(&Hydration::Resident);
        let Some(t) = self.transcripts.get_mut(id) else {
            return;
        };
        if let Some(pending) = t.take_pending() {
            changes.sessions.push(SessionChange {
                session_id: id.to_owned(),
                dirty_from: pending.dirty_from,
                text_only: !pending.structural,
                version: t.version(),
                summary_version: t.summary_version(),
            });
        }
        if (resident || lifecycle_bearing)
            && self.catalog.by_id.contains_key(id)
            && self.catalog.mirror_lifecycle(id, h.directory, &t.lifecycle)
        {
            changes.catalog_changed = true;
        }
    }
}
