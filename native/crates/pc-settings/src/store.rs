//! [`SettingsModel`]: the loaded settings document with optimistic edits,
//! debounced and serialised writes, and authoritative reconciliation. No UI,
//! no threads, no timers: the caller passes `now_ms` into every call, runs
//! the returned requests on a worker, and feeds results back.
//!
//! This is the Rust shape of `updateDesktopSettings` / `syncDesktopSettings` /
//! `refreshDesktopSettings` in `packages/ui/src/lib/persistence.ts`, with the
//! invariants of the sync-state skill made explicit:
//!
//! - **Optimistic edit with a shadow.** [`SettingsModel::edit`] applies the
//!   patch to the visible document at once and records, per key, the value
//!   before the first unconfirmed edit (the shadow).
//! - **Debounce, latest wins.** Edits merge into one pending patch (a later
//!   edit of a key replaces the earlier one) and flush [`DEBOUNCE_MS`] after
//!   the last edit. Keys that echo the last authoritative image are dropped
//!   (React's no-op suppression) so a changed-and-reverted key cannot
//!   overwrite a newer value another client saved.
//! - **Serialised.** One PUT in flight; edits made meanwhile wait in the
//!   pending patch and go out right after, in order. React lets flushes
//!   overlap; serialising removes the response-order race.
//! - **Authoritative responses win.** A PUT answer is the full merged
//!   document (the server may normalise or drop keys); it replaces the
//!   confirmed image, with still-pending edits laid over it.
//! - **Rollback only when safe.** A *definitive* rejection (the server
//!   answered an error, or the client refused) restores each sent key to its
//!   shadow value unless a newer write of the key is pending (it stays) or an
//!   authoritative read arrived since the send (the read's value wins). An
//!   *unknown* outcome (timeout, network, undecodable answer) keeps the
//!   optimistic values, flags [`SettingsModel::needs_reload`] and shows the
//!   error state: rolling back could display a state the server never had.
//!   React has no rollback at all; this is stricter.
//! - **Reads never revert local edits.** A refresh does not start while a
//!   write is pending or in flight and is dropped if one began meanwhile; a
//!   read that started before a PUT answer was adopted is dropped. A failed
//!   read changes nothing. The first read overlays pending and in-flight
//!   edits instead of dropping them.
//! - **Owner identity.** Every request carries its owner (runtime key and
//!   generation); a completion for another owner is ignored, and
//!   [`SettingsModel::switch_owner`] hands back the pending patch to send
//!   against the departing owner.

use serde_json::Value;

use pc_client::ClientError;
use pc_protocol::server::UiSettings;

use crate::model::{
    Appearance, Behaviour, GitSettings, Notifications, Patch, PatchError, ProjectsSettings,
    SectionSet, SettingsDoc, Shortcuts, UiDefaults,
};

/// Edits flush this long after the last one (`SETTINGS_DEBOUNCE_MS`).
pub const DEBOUNCE_MS: u64 = 200;
/// Resume refreshes are at least this far apart (`SETTINGS_REFRESH_MIN_INTERVAL_MS`).
pub const REFRESH_MIN_INTERVAL_MS: u64 = 5_000;
/// A first flush waits at most this long for the initial read, so it can be
/// diffed against it (`SETTINGS_INITIAL_LOAD_TIMEOUT_MS`).
pub const INITIAL_LOAD_GATE_MS: u64 = 3_000;
/// The error state reverts to idle after this long.
pub const ERROR_RESET_MS: u64 = 6_000;

/// The save indicator (`SettingsSaveState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveState {
    Idle,
    Saving,
    Error,
}

/// Which server (and which visit to it) a document belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub key: String,
    pub generation: u64,
}

/// A PUT to send: `client.put_ui_settings(&request.patch.to_ui_settings())`.
#[derive(Debug, Clone, PartialEq)]
pub struct FlushRequest {
    pub seq: u64,
    pub owner: Owner,
    pub patch: Patch,
    /// Sent against an owner the model has left; its result is ignored.
    pub detached: bool,
}

/// Which read this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadKind {
    /// The boot read: adopted even over local edits (which are laid over it).
    Initial,
    /// A resume re-read: dropped when it could revert a local edit.
    Refresh,
}

/// A started read: pass it back to [`SettingsModel::finish_load`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadTicket {
    kind: LoadKind,
    owner: Owner,
    mutation_revision: u64,
    adopt_revision: u64,
}

/// What a finished read did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadResult {
    /// Adopted; these sections changed on screen.
    Applied(SectionSet),
    /// Dropped: another owner, a newer PUT answer, or a local edit.
    Dropped,
    /// The read failed; nothing changed (failure is not an empty document).
    Failed,
}

/// What a finished write did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteResult {
    /// The server's document was adopted; these sections changed on screen.
    Saved(SectionSet),
    /// A definitive rejection: keys were rolled back; these sections changed.
    RolledBack(SectionSet),
    /// The outcome is unknown; optimistic values stay, a reload is advised.
    Unknown,
    /// The request belonged to another owner or an older flush.
    Ignored,
}

/// What an edit changed on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditResult {
    pub changed: SectionSet,
}

#[derive(Debug, Clone)]
struct InFlight {
    seq: u64,
    owner: Owner,
    patch: Patch,
    read_revision: u64,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SettingsModel {
    owner: Owner,
    visible: SettingsDoc,
    confirmed: Option<SettingsDoc>,
    pending: Patch,
    flush_at: Option<u64>,
    pending_since: u64,
    in_flight: Option<InFlight>,
    /// Per key: the value before its first unconfirmed edit (`None` = absent).
    shadow: std::collections::BTreeMap<String, Option<Value>>,
    mutation_revision: u64,
    /// Bumped when a PUT answer is adopted; stale reads compare against it.
    adopt_revision: u64,
    /// Bumped when a read is adopted; rollback compares against it.
    read_revision: u64,
    next_seq: u64,
    loading: bool,
    loaded: bool,
    last_read_ms: Option<u64>,
    save_state: SaveState,
    error_at: Option<u64>,
    needs_reload: bool,
}

impl SettingsModel {
    pub fn new(runtime_key: &str) -> Self {
        Self {
            owner: Owner {
                key: runtime_key.to_owned(),
                generation: 0,
            },
            visible: SettingsDoc::default(),
            confirmed: None,
            pending: Patch::new(),
            flush_at: None,
            pending_since: 0,
            in_flight: None,
            shadow: Default::default(),
            mutation_revision: 0,
            adopt_revision: 0,
            read_revision: 0,
            next_seq: 1,
            loading: false,
            loaded: false,
            last_read_ms: None,
            save_state: SaveState::Idle,
            error_at: None,
            needs_reload: false,
        }
    }

    // --- views -----------------------------------------------------------

    /// What the UI renders: confirmed state with optimistic edits laid over it.
    pub fn doc(&self) -> &SettingsDoc {
        &self.visible
    }

    /// The last authoritative document (a read or a PUT answer).
    pub fn confirmed(&self) -> Option<&SettingsDoc> {
        self.confirmed.as_ref()
    }

    pub fn owner(&self) -> &Owner {
        &self.owner
    }

    /// A first read succeeded for this owner. Before that the typed sections
    /// show defaults, which are not the server's values.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn save_state(&self) -> SaveState {
        self.save_state
    }

    /// A write's outcome is unknown: re-read before trusting the document.
    pub fn needs_reload(&self) -> bool {
        self.needs_reload
    }

    /// Keys edited but not yet acknowledged (pending or in flight).
    pub fn unsaved_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.pending.keys().map(str::to_owned).collect();
        if let Some(flight) = &self.in_flight {
            for key in flight.patch.keys() {
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.to_owned());
                }
            }
        }
        keys
    }

    pub fn appearance(&self) -> Appearance {
        self.visible.appearance()
    }

    pub fn defaults(&self) -> UiDefaults {
        self.visible.defaults()
    }

    pub fn behaviour(&self) -> Behaviour {
        self.visible.behaviour()
    }

    pub fn notifications(&self) -> Notifications {
        self.visible.notifications()
    }

    pub fn shortcuts(&self) -> Shortcuts {
        self.visible.shortcuts()
    }

    pub fn git(&self) -> GitSettings {
        self.visible.git()
    }

    pub fn projects(&self) -> ProjectsSettings {
        self.visible.projects()
    }

    // --- reads -----------------------------------------------------------

    /// Starts a read, or `None` when it must not run: one read at a time; a
    /// refresh also waits for pending/in-flight writes and for
    /// [`REFRESH_MIN_INTERVAL_MS`] since the last read.
    pub fn begin_load(&mut self, kind: LoadKind, now_ms: u64) -> Option<LoadTicket> {
        if self.loading {
            return None;
        }
        if kind == LoadKind::Refresh {
            if !self.pending.is_empty() || self.in_flight.is_some() {
                return None;
            }
            if self
                .last_read_ms
                .is_some_and(|at| now_ms.saturating_sub(at) < REFRESH_MIN_INTERVAL_MS)
            {
                return None;
            }
        }
        self.loading = true;
        Some(LoadTicket {
            kind,
            owner: self.owner.clone(),
            mutation_revision: self.mutation_revision,
            adopt_revision: self.adopt_revision,
        })
    }

    /// A read finished (`client.ui_settings()`).
    pub fn finish_load(
        &mut self,
        ticket: LoadTicket,
        result: Result<UiSettings, ClientError>,
        now_ms: u64,
    ) -> LoadResult {
        if ticket.owner != self.owner {
            return LoadResult::Dropped;
        }
        self.loading = false;
        let Ok(settings) = result else {
            return LoadResult::Failed;
        };
        if ticket.adopt_revision != self.adopt_revision {
            // A PUT answer adopted meanwhile is newer than this read.
            return LoadResult::Dropped;
        }
        let local_edit = ticket.mutation_revision != self.mutation_revision
            || !self.pending.is_empty()
            || self.in_flight.is_some();
        if ticket.kind == LoadKind::Refresh && local_edit {
            return LoadResult::Dropped;
        }
        let doc = SettingsDoc::from_ui_settings(&settings);
        self.read_revision += 1;
        self.last_read_ms = Some(now_ms);
        self.loaded = true;
        self.needs_reload = false;
        let changed = self.adopt(doc);
        LoadResult::Applied(changed)
    }

    /// Makes `doc` the confirmed image and lays unconfirmed edits over it.
    fn adopt(&mut self, doc: SettingsDoc) -> SectionSet {
        let before = self.visible.clone();
        let mut visible = doc.clone();
        if let Some(flight) = &self.in_flight {
            visible.apply(&flight.patch);
        }
        visible.apply(&self.pending);
        // Keys still unconfirmed roll back to the new baseline.
        let still: Vec<String> = self.unsaved_keys();
        self.shadow.retain(|key, _| still.contains(key));
        for key in &still {
            self.shadow.insert(key.clone(), doc.get(key).cloned());
        }
        self.confirmed = Some(doc);
        self.visible = visible;
        before.changed_sections(&self.visible)
    }

    // --- edits -----------------------------------------------------------

    /// Applies `patch` optimistically. Nothing is applied when it is invalid.
    pub fn edit(&mut self, patch: Patch, now_ms: u64) -> Result<EditResult, PatchError> {
        patch.validate()?;
        let before = self.visible.clone();
        let mut touched = false;
        for (key, value) in patch.iter() {
            let tracked = self.pending.contains_key(key)
                || self
                    .in_flight
                    .as_ref()
                    .is_some_and(|f| f.patch.contains_key(key));
            if !tracked && before.get(key) == Some(value) {
                continue;
            }
            self.shadow
                .entry(key.clone())
                .or_insert_with(|| before.get(key).cloned());
            self.pending.set(key, value.clone());
            self.visible.apply(&Patch::new().with(key, value.clone()));
            touched = true;
        }
        if touched {
            if self.pending.len() == patch.len() && self.flush_at.is_none() {
                self.pending_since = now_ms;
            }
            self.mutation_revision += 1;
            self.flush_at = Some(now_ms + DEBOUNCE_MS);
            self.save_state = SaveState::Saving;
            self.error_at = None;
        }
        Ok(EditResult {
            changed: before.changed_sections(&self.visible),
        })
    }

    // --- writes ----------------------------------------------------------

    /// When [`poll`](Self::poll) next has something to do (debounce expiry or
    /// the error reset), for arming one timer.
    pub fn next_wakeup(&self) -> Option<u64> {
        let flush = if self.in_flight.is_none() && !self.pending.is_empty() {
            self.flush_at
        } else {
            None
        };
        let reset = self.error_at.map(|at| at + ERROR_RESET_MS);
        match (flush, reset) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Advances time: resets the error indicator, and returns the PUT to send
    /// when the debounce expired and none is in flight.
    pub fn poll(&mut self, now_ms: u64) -> Option<FlushRequest> {
        if self
            .error_at
            .is_some_and(|at| now_ms >= at + ERROR_RESET_MS)
        {
            self.error_at = None;
            if self.save_state == SaveState::Error {
                self.save_state = SaveState::Idle;
            }
        }
        if self.in_flight.is_some() || self.pending.is_empty() {
            return None;
        }
        if self.flush_at.is_some_and(|at| now_ms < at) {
            return None;
        }
        // Without an authoritative image a patch cannot be told from an echo
        // of server state; wait (bounded) for the boot read.
        if self.confirmed.is_none()
            && self.loading
            && now_ms < self.pending_since.saturating_add(INITIAL_LOAD_GATE_MS)
        {
            return None;
        }
        let mut patch = std::mem::take(&mut self.pending);
        self.flush_at = None;
        if let Some(confirmed) = &self.confirmed {
            let echoes: Vec<String> = patch
                .iter()
                .filter(|(key, value)| confirmed.get(key) == Some(*value))
                .map(|(key, _)| key.clone())
                .collect();
            for key in echoes {
                patch.remove(&key);
                self.shadow.remove(&key);
            }
        }
        if patch.is_empty() {
            self.save_state = SaveState::Idle;
            return None;
        }
        Some(self.start_flight(patch, false))
    }

    /// Sends the pending patch now (page hide, explicit save).
    pub fn flush_now(&mut self, now_ms: u64) -> Option<FlushRequest> {
        self.flush_at = Some(now_ms);
        self.poll(now_ms)
    }

    fn start_flight(&mut self, patch: Patch, detached: bool) -> FlushRequest {
        let seq = self.next_seq;
        self.next_seq += 1;
        let request = FlushRequest {
            seq,
            owner: self.owner.clone(),
            patch: patch.clone(),
            detached,
        };
        if !detached {
            self.in_flight = Some(InFlight {
                seq,
                owner: self.owner.clone(),
                patch,
                read_revision: self.read_revision,
            });
        }
        request
    }

    /// A PUT finished (`client.put_ui_settings(..)`).
    pub fn finish_write(
        &mut self,
        request: &FlushRequest,
        result: Result<UiSettings, ClientError>,
        now_ms: u64,
    ) -> WriteResult {
        let Some(flight) = self.in_flight.take_if(|f| {
            !request.detached
                && f.seq == request.seq
                && f.owner == self.owner
                && f.owner == request.owner
        }) else {
            return WriteResult::Ignored;
        };
        let outcome = match result {
            Ok(settings) => {
                self.adopt_revision += 1;
                let changed = self.adopt(SettingsDoc::from_ui_settings(&settings));
                self.loaded = true;
                self.needs_reload = false;
                self.finish_idle(now_ms);
                WriteResult::Saved(changed)
            }
            Err(error) if is_definitive(&error) => {
                let changed = self.roll_back(&flight);
                self.fail(now_ms);
                WriteResult::RolledBack(changed)
            }
            Err(_) => {
                // The server may or may not have applied it. Keep what the
                // user sees, merge the patch into the baseline so a retry
                // is not suppressed as a no-op, and ask for a re-read.
                self.needs_reload = true;
                if let Some(confirmed) = self.confirmed.as_mut() {
                    confirmed.apply(&flight.patch);
                }
                self.fail(now_ms);
                WriteResult::Unknown
            }
        };
        if !self.pending.is_empty() {
            // Edits made while this write flew go out next, in order.
            self.flush_at = Some(now_ms);
        }
        outcome
    }

    fn finish_idle(&mut self, _now_ms: u64) {
        self.error_at = None;
        self.save_state = if self.pending.is_empty() {
            SaveState::Idle
        } else {
            SaveState::Saving
        };
    }

    fn fail(&mut self, now_ms: u64) {
        self.save_state = SaveState::Error;
        self.error_at = Some(now_ms);
    }

    /// Restores the keys of a rejected write; see the module docs.
    fn roll_back(&mut self, flight: &InFlight) -> SectionSet {
        let before = self.visible.clone();
        let read_since = self.read_revision != flight.read_revision;
        for key in flight.patch.keys().map(str::to_owned).collect::<Vec<_>>() {
            if self.pending.contains_key(&key) {
                continue; // a newer write of the key stays visible
            }
            let previous = if read_since {
                self.confirmed.as_ref().and_then(|c| c.get(&key).cloned())
            } else {
                match self.shadow.get(&key) {
                    Some(shadow) => shadow.clone(),
                    None => self.confirmed.as_ref().and_then(|c| c.get(&key).cloned()),
                }
            };
            self.visible.restore(&key, previous);
            self.shadow.remove(&key);
        }
        before.changed_sections(&self.visible)
    }

    // --- owner switch --------------------------------------------------------

    /// Moves to another server. The pending patch is returned as a detached
    /// request to send against the departing owner (run it on the same
    /// serialised settings worker, after any write already in flight); the
    /// model then starts empty and unloaded, and completions of the old
    /// owner's requests are ignored.
    pub fn switch_owner(&mut self, runtime_key: &str) -> Option<FlushRequest> {
        let drained = if self.pending.is_empty() {
            None
        } else {
            let patch = std::mem::take(&mut self.pending);
            Some(self.start_flight(patch, true))
        };
        let generation = self.owner.generation + 1;
        let next_seq = self.next_seq;
        *self = SettingsModel::new(runtime_key);
        self.owner.generation = generation;
        self.next_seq = next_seq;
        drained
    }
}

/// Whether the failure proves the server did not apply the write.
fn is_definitive(error: &ClientError) -> bool {
    matches!(error, ClientError::Server { .. } | ClientError::Invalid(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Appearance, Behaviour, Section};
    use serde_json::json;

    fn settings(value: Value) -> UiSettings {
        UiSettings(value.as_object().unwrap().clone())
    }

    fn server_error(status: u16) -> ClientError {
        ClientError::from_response(status, r#"{"error":"Invalid UI settings"}"#, None)
    }

    fn loaded(doc: Value) -> SettingsModel {
        let mut model = SettingsModel::new("local");
        let ticket = model.begin_load(LoadKind::Initial, 0).unwrap();
        assert!(matches!(
            model.finish_load(ticket, Ok(settings(doc)), 0),
            LoadResult::Applied(_)
        ));
        model
    }

    fn set(key: &str, value: Value) -> Patch {
        Patch::new().with(key, value)
    }

    #[test]
    fn a_failed_read_changes_nothing_and_the_first_read_loads() {
        let mut model = SettingsModel::new("local");
        assert!(!model.is_loaded());
        let ticket = model.begin_load(LoadKind::Initial, 0).unwrap();
        assert!(
            model.begin_load(LoadKind::Initial, 0).is_none(),
            "one read at a time"
        );
        assert_eq!(
            model.finish_load(ticket, Err(ClientError::Timeout), 0),
            LoadResult::Failed
        );
        assert!(!model.is_loaded());
        let ticket = model.begin_load(LoadKind::Initial, 1).unwrap();
        let result = model.finish_load(ticket, Ok(settings(json!({"fontSize": 120}))), 1);
        let LoadResult::Applied(changed) = result else {
            panic!()
        };
        assert!(changed.contains(Section::Appearance));
        assert!(model.is_loaded());
        assert_eq!(model.appearance().font_size, 120.0);
    }

    #[test]
    fn an_empty_document_is_a_successful_read() {
        let model = loaded(json!({}));
        assert!(model.is_loaded());
        assert_eq!(
            model.appearance(),
            Appearance::from_doc(&SettingsDoc::default())
        );
    }

    #[test]
    fn edits_apply_at_once_and_flush_after_the_debounce() {
        let mut model = loaded(json!({"fontSize": 100}));
        let result = model
            .edit(Appearance::font_size_patch(120.0), 1_000)
            .unwrap();
        assert!(result.changed.contains(Section::Appearance));
        assert_eq!(model.appearance().font_size, 120.0);
        assert_eq!(model.save_state(), SaveState::Saving);
        assert_eq!(model.next_wakeup(), Some(1_200));
        assert!(model.poll(1_199).is_none());
        let request = model.poll(1_200).unwrap();
        assert_eq!(request.patch.get("fontSize"), Some(&json!(120)));
        assert!(model.poll(5_000).is_none(), "one write in flight");
    }

    #[test]
    fn rapid_edits_coalesce_and_the_latest_value_wins() {
        let mut model = loaded(json!({}));
        model.edit(set("fontSize", json!(110)), 0).unwrap();
        model.edit(set("fontSize", json!(130)), 100).unwrap();
        model.edit(set("padding", json!(90)), 150).unwrap();
        assert!(model.poll(300).is_none(), "debounce restarts on each edit");
        let request = model.poll(350).unwrap();
        assert_eq!(request.patch.get("fontSize"), Some(&json!(130)));
        assert_eq!(request.patch.get("padding"), Some(&json!(90)));
        assert_eq!(request.patch.len(), 2);
    }

    #[test]
    fn a_key_changed_and_reverted_is_not_sent() {
        let mut model = loaded(json!({"fontSize": 100, "padding": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        model.edit(set("fontSize", json!(100)), 10).unwrap();
        model.edit(set("padding", json!(80)), 20).unwrap();
        let request = model.poll(300).unwrap();
        assert!(!request.patch.contains_key("fontSize"));
        assert!(request.patch.contains_key("padding"));
    }

    #[test]
    fn a_patch_that_echoes_the_server_sends_nothing() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        model.edit(set("fontSize", json!(100)), 10).unwrap();
        assert!(model.poll(300).is_none());
        assert_eq!(model.save_state(), SaveState::Idle);
        assert!(model.unsaved_keys().is_empty());
    }

    #[test]
    fn a_noop_edit_of_an_untouched_key_does_nothing() {
        let mut model = loaded(json!({"fontSize": 100}));
        let result = model.edit(set("fontSize", json!(100)), 0).unwrap();
        assert!(result.changed.is_empty());
        assert_eq!(model.save_state(), SaveState::Idle);
        assert_eq!(model.next_wakeup(), None);
    }

    #[test]
    fn invalid_patches_apply_nothing() {
        let mut model = loaded(json!({}));
        let error = model
            .edit(set("sessionAutoArchiveAfterDays", json!(400)), 0)
            .unwrap_err();
        assert_eq!(
            error,
            PatchError::InvalidValue("sessionAutoArchiveAfterDays".into())
        );
        assert!(model.doc().get("sessionAutoArchiveAfterDays").is_none());
        assert!(
            model
                .edit(set("serverUpdateChannel", json!("beta")), 0)
                .is_err()
        );
        assert_eq!(model.save_state(), SaveState::Idle);
    }

    #[test]
    fn writes_are_serialised_and_edits_during_a_flight_go_out_next() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(110)), 0).unwrap();
        let first = model.poll(200).unwrap();
        model.edit(set("fontSize", json!(120)), 250).unwrap();
        model.edit(set("padding", json!(90)), 260).unwrap();
        assert!(
            model.poll(1_000).is_none(),
            "the first write is still in flight"
        );
        // The server answers the first write with its full document.
        let answer = settings(json!({"fontSize": 110}));
        let result = model.finish_write(&first, Ok(answer), 1_100);
        assert!(matches!(result, WriteResult::Saved(_)));
        // The newer edit is laid over the answer: no flicker back to 110.
        assert_eq!(model.appearance().font_size, 120.0);
        let second = model.poll(1_100).unwrap();
        assert_eq!(second.patch.get("fontSize"), Some(&json!(120)));
        assert_eq!(second.patch.get("padding"), Some(&json!(90)));
        assert!(second.seq > first.seq);
    }

    #[test]
    fn the_put_answer_is_authoritative_and_unknown_keys_survive() {
        let mut model = loaded(json!({"futureKey": {"a": 1}, "fontSize": 100}));
        model.edit(set("fontSize", json!(120)), 0).unwrap();
        let request = model.poll(200).unwrap();
        assert!(
            !request.patch.contains_key("futureKey"),
            "a patch never names keys it did not change"
        );
        // The server normalised the value and added a key of its own.
        let answer = settings(json!({"futureKey": {"a": 2}, "fontSize": 120, "serverAdded": true}));
        model.finish_write(&request, Ok(answer), 300);
        assert_eq!(model.doc().get("futureKey"), Some(&json!({"a": 2})));
        assert_eq!(model.doc().get("serverAdded"), Some(&json!(true)));
        assert_eq!(model.doc().unknown_keys().len(), 2);
        assert_eq!(model.save_state(), SaveState::Idle);
        // A later edit of an unrelated key still does not touch them.
        model.edit(set("padding", json!(90)), 400).unwrap();
        let next = model.poll(600).unwrap();
        assert_eq!(next.patch.keys().collect::<Vec<_>>(), vec!["padding"]);
    }

    #[test]
    fn a_definitive_failure_rolls_back_to_the_shadow() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        model.edit(set("padding", json!(70)), 0).unwrap();
        let request = model.poll(200).unwrap();
        let result = model.finish_write(&request, Err(server_error(400)), 300);
        let WriteResult::RolledBack(changed) = result else {
            panic!("{result:?}")
        };
        assert!(changed.contains(Section::Appearance));
        assert_eq!(model.appearance().font_size, 100.0);
        assert!(
            model.doc().get("padding").is_none(),
            "an absent key is removed again"
        );
        assert_eq!(model.save_state(), SaveState::Error);
        assert!(!model.needs_reload());
        assert!(model.unsaved_keys().is_empty());
    }

    #[test]
    fn a_newer_write_of_the_same_key_survives_an_older_failure() {
        let mut model = loaded(json!({"fontSize": 100, "padding": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        model.edit(set("padding", json!(70)), 0).unwrap();
        let first = model.poll(200).unwrap();
        model.edit(set("fontSize", json!(170)), 250).unwrap();
        model.finish_write(&first, Err(server_error(400)), 300);
        assert_eq!(
            model.appearance().font_size,
            170.0,
            "newer pending write stays"
        );
        assert_eq!(
            model.appearance().padding,
            100.0,
            "the other key rolled back"
        );
        // The newer write goes out and, if it also fails, returns to the original.
        let second = model.poll(300).unwrap();
        assert_eq!(second.patch.get("fontSize"), Some(&json!(170)));
        model.finish_write(&second, Err(server_error(400)), 400);
        assert_eq!(model.appearance().font_size, 100.0);
    }

    #[test]
    fn an_authoritative_read_during_a_flight_wins_over_the_rollback() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        let request = model.poll(200).unwrap();
        // The first read adopts while the write flies (another client saved 130).
        let ticket = model.begin_load(LoadKind::Initial, 250).unwrap();
        model.finish_load(ticket, Ok(settings(json!({"fontSize": 130}))), 260);
        assert_eq!(
            model.appearance().font_size,
            150.0,
            "the in-flight edit is laid over the read"
        );
        model.finish_write(&request, Err(server_error(500)), 300);
        assert_eq!(
            model.appearance().font_size,
            130.0,
            "not the stale shadow of 100"
        );
    }

    #[test]
    fn an_unknown_outcome_keeps_the_values_and_asks_for_a_reload() {
        for error in [
            ClientError::Timeout,
            ClientError::Network("reset".into()),
            ClientError::Decode("x".into()),
        ] {
            let mut model = loaded(json!({"fontSize": 100}));
            model.edit(set("fontSize", json!(150)), 0).unwrap();
            let request = model.poll(200).unwrap();
            assert_eq!(
                model.finish_write(&request, Err(error), 300),
                WriteResult::Unknown
            );
            assert_eq!(model.appearance().font_size, 150.0);
            assert!(model.needs_reload());
            assert_eq!(model.save_state(), SaveState::Error);
            // A retry is not suppressed as an echo of the old image.
            model.edit(set("fontSize", json!(100)), 400).unwrap();
            assert!(model.poll(600).is_some());
        }
    }

    #[test]
    fn the_error_state_resets_after_six_seconds() {
        let mut model = loaded(json!({}));
        model.edit(set("padding", json!(70)), 0).unwrap();
        let request = model.poll(200).unwrap();
        model.finish_write(&request, Err(server_error(400)), 1_000);
        assert_eq!(model.save_state(), SaveState::Error);
        assert_eq!(model.next_wakeup(), Some(7_000));
        model.poll(6_999);
        assert_eq!(model.save_state(), SaveState::Error);
        model.poll(7_000);
        assert_eq!(model.save_state(), SaveState::Idle);
    }

    #[test]
    fn a_refresh_never_reverts_local_edits() {
        let mut model = loaded(json!({"fontSize": 100}));
        // Not allowed while an edit is pending.
        model.edit(set("fontSize", json!(150)), 10_000).unwrap();
        assert!(model.begin_load(LoadKind::Refresh, 10_000).is_none());
        let request = model.poll(10_200).unwrap();
        assert!(
            model.begin_load(LoadKind::Refresh, 10_200).is_none(),
            "nor while a write flies"
        );
        model.finish_write(&request, Ok(settings(json!({"fontSize": 150}))), 10_300);
        // A refresh that started clean but met a local edit is dropped.
        let ticket = model.begin_load(LoadKind::Refresh, 20_000).unwrap();
        model.edit(set("fontSize", json!(160)), 20_050).unwrap();
        let result = model.finish_load(ticket, Ok(settings(json!({"fontSize": 100}))), 20_100);
        assert_eq!(result, LoadResult::Dropped);
        assert_eq!(model.appearance().font_size, 160.0);
    }

    #[test]
    fn refreshes_are_rate_limited_and_adopt_other_clients_changes() {
        let mut model = loaded(json!({"sidebarViewMode": "workspace"}));
        assert!(
            model.begin_load(LoadKind::Refresh, 4_999).is_none(),
            "within 5 s of the last read"
        );
        let ticket = model.begin_load(LoadKind::Refresh, 5_000).unwrap();
        let result = model.finish_load(
            ticket,
            Ok(settings(json!({"sidebarViewMode": "threads"}))),
            5_001,
        );
        assert!(matches!(result, LoadResult::Applied(c) if c.contains(Section::Appearance)));
        assert_eq!(model.appearance().sidebar_view_mode.as_str(), "threads");
    }

    #[test]
    fn a_read_that_started_before_a_put_answer_is_dropped() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        let request = model.poll(200).unwrap();
        let stale = model.begin_load(LoadKind::Initial, 210).unwrap();
        model.finish_write(&request, Ok(settings(json!({"fontSize": 150}))), 300);
        let result = model.finish_load(stale, Ok(settings(json!({"fontSize": 100}))), 310);
        assert_eq!(result, LoadResult::Dropped);
        assert_eq!(model.appearance().font_size, 150.0);
        assert_eq!(
            model.confirmed().unwrap().get("fontSize"),
            Some(&json!(150))
        );
    }

    #[test]
    fn the_first_flush_waits_for_the_boot_read_but_only_briefly() {
        let mut model = SettingsModel::new("local");
        let ticket = model.begin_load(LoadKind::Initial, 0).unwrap();
        model.edit(set("fontSize", json!(150)), 100).unwrap();
        assert!(
            model.poll(400).is_none(),
            "waits for the read it would be diffed against"
        );
        assert!(model.poll(3_099).is_none());
        let request = model.poll(3_100).expect("sent unsuppressed after 3 s");
        assert!(request.patch.contains_key("fontSize"));
        // A read that finishes in time lets an echo be suppressed instead.
        let mut model = SettingsModel::new("local");
        let ticket2 = model.begin_load(LoadKind::Initial, 0).unwrap();
        model.edit(set("fontSize", json!(100)), 10).unwrap();
        assert!(model.poll(300).is_none());
        model.finish_load(ticket2, Ok(settings(json!({"fontSize": 100}))), 350);
        assert!(
            model.poll(350).is_none(),
            "echo of the server: nothing to send"
        );
        drop(ticket);
    }

    #[test]
    fn a_stale_owner_completion_is_ignored_and_the_pending_patch_drains() {
        let mut model = loaded(json!({"fontSize": 100}));
        model.edit(set("fontSize", json!(150)), 0).unwrap();
        let in_flight = model.poll(200).unwrap();
        model.edit(set("padding", json!(70)), 250).unwrap();
        let drained = model.switch_owner("remote:other").unwrap();
        assert!(drained.detached);
        assert_eq!(drained.owner.key, "local");
        assert_eq!(drained.patch.keys().collect::<Vec<_>>(), vec!["padding"]);
        assert_eq!(model.owner().key, "remote:other");
        assert!(!model.is_loaded());
        assert!(model.doc().raw().is_empty());
        assert_eq!(model.save_state(), SaveState::Idle);
        // Late completions of the old owner change nothing.
        assert_eq!(
            model.finish_write(&in_flight, Ok(settings(json!({"fontSize": 150}))), 400),
            WriteResult::Ignored
        );
        assert_eq!(
            model.finish_write(&drained, Err(server_error(400)), 400),
            WriteResult::Ignored
        );
        assert!(model.doc().raw().is_empty());
        // So does a read started for the old owner.
        let mut model = loaded(json!({}));
        let ticket = model.begin_load(LoadKind::Refresh, 10_000).unwrap();
        model.switch_owner("remote:other");
        assert_eq!(
            model.finish_load(ticket, Ok(settings(json!({"fontSize": 99}))), 10_001),
            LoadResult::Dropped
        );
    }

    #[test]
    fn switching_owner_with_nothing_pending_drains_nothing() {
        let mut model = loaded(json!({}));
        assert!(model.switch_owner("remote").is_none());
    }

    #[test]
    fn flush_now_skips_the_debounce() {
        let mut model = loaded(json!({}));
        model.edit(set("padding", json!(70)), 0).unwrap();
        assert!(model.flush_now(5).is_some());
        assert!(model.flush_now(6).is_none());
    }

    #[test]
    fn sections_report_what_each_edit_changed() {
        let mut model = loaded(json!({}));
        let c = model
            .edit(
                Behaviour::follow_up_patch(crate::fields::FollowUpBehavior::Steer),
                0,
            )
            .unwrap();
        assert!(c.changed.contains(Section::Behaviour) && !c.changed.contains(Section::Appearance));
        assert_eq!(model.behaviour().follow_up.as_str(), "steer");
        let c = model.edit(set("someFutureKey", json!(1)), 0).unwrap();
        assert!(c.changed.contains(Section::Other));
    }
}
