//! The draft session runtime (`plugins/draftRuntime.ts`, the storage shape of
//! `plugins/rememberedControls.ts`, and what `plugins/useDraftRuntime.ts` drives).
//!
//! A draft session is a Pi runtime started for the open new-session draft before
//! anything is sent, so the folder's extensions can declare their composer controls and
//! run their commands. The daemon keeps it out of listings and marks its events `draft`.
//! Sending adopts it; closing the draft or moving it to another folder discards it.
//!
//! React's module mixes state with HTTP, timers and zustand. This one is a pure state
//! machine: every method takes the clock as a `now: Instant` parameter, never reads it,
//! and returns the [`Effect`]s the caller performs in order (HTTP, composer changes,
//! toasts, persistence). The caller feeds results back (`on_health`, `on_created`,
//! `on_control_result`, `on_push_failed`), and fires timers by calling [`DraftRuntime::tick`]
//! at [`DraftRuntime::next_deadline`]. Nothing here does IO.
//!
//! Dropped on purpose: runtime-key logic (`getRuntimeKey`, `entry.runtimeKey`). Native
//! has one server per connection and a server switch drops the whole `DraftRuntime`, so
//! there is no second server whose entry could be confused with the current one. For the
//! same reason the remembered controls are keyed by folder only.
//!
//! The shell wiring is `draft_wiring.rs`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use pc_protocol::enums::{LifecycleState, RuntimeState, ThinkingLevel};
use pc_protocol::events::{Event, EventEnvelope};
use pc_protocol::extension::{ComposerControl, ComposerControlKind, ComposerControlMenuEntry};
use pc_protocol::model::ModelRef;
use pc_protocol::payloads::ControlPayload;
use pc_protocol::rest::{RuntimeHealth, SessionDetailResponse};
use serde_json::Value;

use crate::composer_toggles::{ControlValue, control_value, has_value};

/// `DRAFT_FAILURE_BACKOFF_MS`: a new attempt after a failed start waits this long.
pub const DRAFT_FAILURE_BACKOFF: Duration = Duration::from_secs(30);
/// `PICK_PENDING_MS`: a sent click is shown this long at most before the extension must have confirmed it.
pub const PICK_PENDING: Duration = Duration::from_secs(8);
/// `MODEL_PUSH_DELAY_MS`: model and thinking picks reach the runtime after this pause.
pub const MODEL_PUSH_DELAY: Duration = Duration::from_millis(300);
/// `MAX_STARTING_BUFFER`.
const MAX_STARTING_BUFFER: usize = 64;
/// `ECHO_TTL_MS`: how long a pushed model or thinking waits for its echo.
const ECHO_TTL: Duration = Duration::from_secs(5);
/// `PICK_SETTLE_MS`: a send waits at most this long for clicks still running on the draft
/// session (see [`DraftRuntime::settling`]); the caller owns the wait.
pub const PICK_SETTLE: Duration = Duration::from_millis(1_500);
/// The daemon capability a server needs to host draft sessions.
const DRAFT_CAPABILITY: &str = "sessions.discardDraft";

// ---------------------------------------------------------------------------
// Small types
// ---------------------------------------------------------------------------

/// `DraftRuntimeStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Starting,
    Ready,
    Failed,
    Expired,
}

/// An insertion-ordered map. JS objects keep insertion order and `drainPicks`,
/// `applyDraftControlPicks` and `followRuntimeControls` depend on it, so a `BTreeMap`
/// (alphabetical) would run clicks in another order than React does.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderedMap<V>(Vec<(String, V)>);

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> OrderedMap<V> {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn get(&self, id: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == id).map(|(_, v)| v)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// Replace in place or add at the end, like assigning a JS object key.
    pub fn insert(&mut self, id: String, value: V) {
        match self.0.iter_mut().find(|(k, _)| *k == id) {
            Some(slot) => slot.1 = value,
            None => self.0.push((id, value)),
        }
    }

    pub fn remove(&mut self, id: &str) -> Option<V> {
        let at = self.0.iter().position(|(k, _)| k == id)?;
        Some(self.0.remove(at).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `DraftPick`: a click made in the draft, waiting for its runtime or already sent there.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub value: ControlValue,
    /// Sent to the draft session; it stays shown until the extension reports it.
    pub sent_at: Option<Instant>,
    /// Identity of this click. React compares pick objects (`dropPick(.., only)`) so a
    /// timer or reply for an older click cannot clear a newer one; a token does that here.
    token: PickToken,
}

/// Identity of one `Pick` object (see [`Pick::token`]).
pub type PickToken = u64;

static NO_PICKS: OrderedMap<Pick> = OrderedMap::new();

/// `DraftRuntimeTarget`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub draft_id: String,
    pub directory: String,
}

/// `draftRuntimeTargetOf`: the draft a runtime is started for, or none: a closed draft, or
/// one whose session does not exist in its folder yet (`blocked`: a worktree or branch to
/// create first, or a fork) shows the remembered controls only.
pub fn target_of(
    open: bool,
    draft_id: &str,
    directory_override: Option<&str>,
    blocked: bool,
    default_directory: Option<&str>,
) -> Option<Target> {
    if !open || draft_id.is_empty() || blocked {
        return None;
    }
    let directory = draft_directory_of(directory_override, default_directory)?;
    Some(Target {
        draft_id: draft_id.to_owned(),
        directory,
    })
}

/// `draftDirectoryOf`: the folder a draft's session is created in, warmed or not.
pub fn draft_directory_of(
    directory_override: Option<&str>,
    default_directory: Option<&str>,
) -> Option<String> {
    [directory_override, default_directory]
        .into_iter()
        .flatten()
        .find(|d| !d.is_empty())
        .map(str::to_owned)
}

/// `applyControlEvent`: replace in place, add at the end, or remove.
pub fn apply_control_event(
    controls: &[ComposerControl],
    payload: &ControlPayload,
) -> Vec<ComposerControl> {
    if payload.removed == Some(true)
        && let Some(id) = &payload.id
    {
        return controls.iter().filter(|c| &c.id != id).cloned().collect();
    }
    let mut next = controls.to_vec();
    let Some(control) = &payload.control else {
        return next;
    };
    match next.iter().position(|c| c.id == control.id) {
        Some(at) => next[at] = control.clone(),
        None => next.push(control.clone()),
    }
    next
}

/// What the runtime reads from the composer (`useConfigStore`).
pub trait Composer {
    /// `composerSelection`: the composer's model, and its thinking when it is a Pi thinking level.
    fn selection(&self) -> (Option<ModelRef>, Option<ThinkingLevel>);
    /// The provider lists this model.
    fn listed(&self, model: &ModelRef) -> bool;
    /// `getCurrentModelVariants().includes(thinking)` for the composer showing `model`.
    fn supports(&self, model: &ModelRef, thinking: &ThinkingLevel) -> bool;
}

/// The IO and composer changes a call asks the caller to perform, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// `fetchPiRuntimeHealth`; answer with `on_health(generation, ..)`.
    Health { generation: u64 },
    /// `piClient.createSession({ cwd: directory, draft: true, model?, thinking? })`; answer
    /// with `on_created(generation, ..)`.
    Create {
        generation: u64,
        directory: String,
        model: Option<ModelRef>,
        thinking: Option<ThinkingLevel>,
    },
    /// `discard`: `discardDraftSession`, errors ignored.
    Discard { session: String, directory: String },
    /// `setSessionModel`; failure goes to `on_push_failed(PushKind::Model, echo_token, ..)`.
    SetModel {
        session: String,
        directory: String,
        model: ModelRef,
        echo_token: u64,
    },
    /// `setSessionThinking`; failure goes to `on_push_failed(PushKind::Thinking, echo_token, ..)`.
    SetThinking {
        session: String,
        directory: String,
        thinking: ThinkingLevel,
        echo_token: u64,
    },
    /// `runExtensionControl`; answer with `on_control_result(pick_token, ..)`. `ControlValue::None`
    /// sends no `value`.
    RunControl {
        session: String,
        directory: String,
        id: String,
        value: ControlValue,
        pick_token: PickToken,
    },
    /// The runtime changed its model: the composer takes it (provider and model together).
    SetComposerModel(ModelRef),
    /// The runtime changed its thinking: the composer takes it.
    SetComposerThinking(ThinkingLevel),
    /// `rememberControls(.., { authoritative: true })`: call [`Remembered::remember`].
    Remember {
        directory: String,
        controls: Vec<ComposerControl>,
    },
    /// `toast.error(..)`, React's copy verbatim.
    Toast(String),
}

/// Which push failed (`setSessionModel` or `setSessionThinking`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushKind {
    Model,
    Thinking,
}

/// What a failed `runExtensionControl` was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlError {
    /// `isSessionGone`: the error code was `INVALID_SESSION`.
    Gone,
    Other,
}

/// `ConsumedDraftRuntime`.
#[derive(Debug, Clone, PartialEq)]
pub struct Consumed {
    pub session_id: String,
    /// Set when an extension chose a model the composer does not list: the draft session's own
    /// model and thinking, for the adopting create to send instead of the composer's.
    pub runtime_selection: Option<(ModelRef, Option<ThinkingLevel>)>,
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// `DraftRuntimeEntry` (minus `runtimeKey`).
#[derive(Debug, Clone)]
struct Entry {
    draft_id: String,
    directory: String,
    status: Status,
    session_id: Option<String>,
    /// The runtime's controls once it reported them; kept after it expires.
    controls: Option<Vec<ComposerControl>>,
    model: Option<ModelRef>,
    thinking: Option<ThinkingLevel>,
    failed_at: Option<Instant>,
    /// The server has no draft sessions: never try again.
    unsupported: bool,
    /// The runtime's model was set by an extension and is not one the composer lists.
    model_unlisted: bool,
    /// A model turn started in this draft's session (`releasePromoted`).
    turn_started: bool,
}

#[derive(Debug, Clone)]
struct PicksState {
    draft_id: String,
    values: OrderedMap<Pick>,
}

#[derive(Debug, Clone)]
struct Chosen {
    draft_id: String,
    values: OrderedMap<ControlValue>,
}

/// `PendingEcho`: the last value sent to the runtime whose echo has not come back.
#[derive(Debug, Clone)]
struct Echo {
    key: String,
    until: Instant,
    token: u64,
}

/// The click `drainPicks` is awaiting (`draining`).
#[derive(Debug, Clone)]
struct InFlight {
    token: PickToken,
    draft_id: String,
    session: String,
    id: String,
    label: String,
    /// `controlHasValue(control)` of the control as it was when sent.
    valued: bool,
    value: ControlValue,
}

/// The `setTimeout(PICK_PENDING_MS)` of a sent click.
#[derive(Debug, Clone)]
struct PickTimer {
    token: PickToken,
    at: Instant,
    draft_id: String,
    id: String,
}

fn same_model(a: Option<&ModelRef>, b: Option<&ModelRef>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

fn model_key(model: &ModelRef) -> String {
    format!("{}\n{}", model.provider_id, model.model_id)
}

fn is_echo(slot: &Option<Echo>, key: &str, now: Instant) -> bool {
    slot.as_ref().is_some_and(|s| s.key == key && now < s.until)
}

/// The draft runtime: one entry, the open draft's clicks, and the module-level state of
/// `draftRuntime.ts` (generation, starting buffer, echo slots, push timer, draining flag).
#[derive(Debug, Default)]
pub struct DraftRuntime {
    entry: Option<Entry>,
    picks: Option<PicksState>,
    chosen: Option<Chosen>,
    /// Generation of the current start: a start that lands after its draft was released or
    /// replaced discards what it started.
    generation: u64,
    /// Draft events for a session not known yet (a start still in flight).
    starting_buffer: Vec<EventEnvelope>,
    /// The folder each outstanding `Create` was asked for, by generation.
    create_dirs: Vec<(u64, String)>,
    pushed_model: Option<Echo>,
    pushed_thinking: Option<Echo>,
    /// `pushTimer`: when the 300 ms push is due.
    push_at: Option<Instant>,
    /// `draining`: a click is out and its answer is awaited.
    in_flight: Option<InFlight>,
    last_restart_at: Option<Instant>,
    timers: Vec<PickTimer>,
    /// Source of pick and echo tokens.
    counter: u64,
}

impl DraftRuntime {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    fn token(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    // ----------------------------------------------------------------- reads

    /// `useDraftComposerControls`: the draft runtime's own controls once reported (kept while it
    /// restarts); `None` means the caller draws the folder's remembered ones.
    pub fn controls_for(&self, draft_id: &str, directory: &str) -> Option<&[ComposerControl]> {
        self.own(draft_id, directory)?.controls.as_deref()
    }

    /// The status of this draft's entry in this folder.
    pub fn status_for(&self, draft_id: &str, directory: &str) -> Option<Status> {
        self.own(draft_id, directory).map(|e| e.status)
    }

    /// The draft's clicks, by control id, in click order.
    pub fn picks_for(&self, draft_id: &str) -> &OrderedMap<Pick> {
        match &self.picks {
            Some(p) if p.draft_id == draft_id => &p.values,
            _ => &NO_PICKS,
        }
    }

    /// The draft has a ready draft session.
    pub fn is_ready_for(&self, draft_id: &str) -> bool {
        self.entry
            .as_ref()
            .is_some_and(|e| e.draft_id == draft_id && e.status == Status::Ready)
    }

    #[cfg(test)]
    /// When the current entry's start failed.
    pub fn failed_at(&self) -> Option<Instant> {
        self.entry.as_ref().and_then(|e| e.failed_at)
    }

    /// When a failed start may be retried (`useDraftRuntime`'s retry timer); `None` unless the
    /// entry is failed with a known failure time (a promoted or unsupported one never retries).
    pub fn retry_at(&self) -> Option<Instant> {
        let e = self.entry.as_ref()?;
        if e.status != Status::Failed || e.unsupported || e.turn_started {
            return None;
        }
        e.failed_at.map(|at| at + DRAFT_FAILURE_BACKOFF)
    }

    /// The entry's status regardless of draft (the hook's `status`).
    pub fn status(&self) -> Option<Status> {
        self.entry.as_ref().map(|e| e.status)
    }

    #[cfg(test)]
    /// The runtime's model is one an extension set and the composer does not list.
    pub fn model_unlisted(&self) -> bool {
        self.entry.as_ref().is_some_and(|e| e.model_unlisted)
    }

    /// `installReleaseWatcher`: whether the entry must be released for the draft's current
    /// target (an unsupported entry stays).
    pub fn should_release(&self, target: Option<&Target>) -> bool {
        let Some(e) = &self.entry else { return false };
        if e.unsupported {
            return false;
        }
        match target {
            Some(t) => t.draft_id != e.draft_id || t.directory != e.directory,
            None => true,
        }
    }

    /// The release watcher's picks reset: clicks of a draft that is not the open one are forgotten.
    pub fn forget_picks_unless(&mut self, open_draft_id: Option<&str>) {
        if let Some(p) = &self.picks
            && Some(p.draft_id.as_str()) != open_draft_id
        {
            self.picks = None;
        }
    }

    /// What `settleDraftPicks` waits on: the draft has a ready session and a click still runs on
    /// it (`draining`, or a sent click not yet confirmed). The caller waits at most
    /// [`PICK_SETTLE`], re-checking after each call it makes into the runtime.
    pub fn settling(&self, draft_id: &str) -> bool {
        self.is_ready_for(draft_id)
            && (self.in_flight.is_some()
                || self
                    .picks_for(draft_id)
                    .iter()
                    .any(|(_, p)| p.sent_at.is_some()))
    }

    /// The earliest moment [`DraftRuntime::tick`] has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.timers.iter().map(|t| t.at).chain(self.push_at).min()
    }

    fn own(&self, draft_id: &str, directory: &str) -> Option<&Entry> {
        self.entry
            .as_ref()
            .filter(|e| e.draft_id == draft_id && e.directory == directory)
    }

    // ---------------------------------------------------------------- picks

    fn set_picks(&mut self, draft_id: &str, values: OrderedMap<Pick>) {
        self.picks = if values.is_empty() {
            None
        } else {
            Some(PicksState {
                draft_id: draft_id.to_owned(),
                values,
            })
        };
    }

    fn current_picks(&self, draft_id: &str) -> OrderedMap<Pick> {
        self.picks_for(draft_id).clone()
    }

    /// `dropPick`: `only` is the click a timer or reply was for; an older one must not clear a newer.
    fn drop_pick(&mut self, draft_id: &str, id: &str, only: Option<PickToken>) -> bool {
        let Some(picks) = &self.picks else {
            return false;
        };
        if picks.draft_id != draft_id {
            return false;
        }
        let Some(pick) = picks.values.get(id) else {
            return false;
        };
        if only.is_some_and(|t| t != pick.token) {
            return false;
        }
        let token = pick.token;
        let mut values = picks.values.clone();
        values.remove(id);
        self.timers.retain(|t| t.token != token);
        self.set_picks(draft_id, values);
        true
    }

    fn chosen_for(&self, draft_id: &str) -> OrderedMap<ControlValue> {
        match &self.chosen {
            Some(c) if c.draft_id == draft_id => c.values.clone(),
            _ => OrderedMap::new(),
        }
    }

    fn choose(&mut self, draft_id: &str, id: &str, value: ControlValue) {
        let mut values = self.chosen_for(draft_id);
        values.insert(id.to_owned(), value);
        self.chosen = Some(Chosen {
            draft_id: draft_id.to_owned(),
            values,
        });
    }

    /// `unchoose`: a click the draft session never confirmed; the composer shows the session's
    /// value again, so that is what the draft has.
    fn unchoose(&mut self, draft_id: &str, id: &str) {
        let Some(chosen) = &self.chosen else { return };
        if chosen.draft_id != draft_id || !chosen.values.contains(id) {
            return;
        }
        let mut values = chosen.values.clone();
        let reported = self
            .entry
            .as_ref()
            .filter(|e| e.draft_id == draft_id)
            .and_then(|e| e.controls.as_ref())
            .and_then(|cs| cs.iter().find(|c| c.id == id));
        match reported {
            Some(c) if has_value(c) => values.insert(id.to_owned(), control_value(c)),
            _ => {
                values.remove(id);
            }
        }
        self.chosen = Some(Chosen {
            draft_id: draft_id.to_owned(),
            values,
        });
    }

    /// `unsendPicks`: the draft session is gone and the clicks go to the next one.
    fn unsend_picks(&mut self) {
        let Some(picks) = &self.picks else { return };
        if !picks.values.iter().any(|(_, p)| p.sent_at.is_some()) {
            return;
        }
        let draft_id = picks.draft_id.clone();
        let old: Vec<(String, ControlValue)> = picks
            .values
            .iter()
            .map(|(id, p)| (id.clone(), p.value.clone()))
            .collect();
        let mut values = OrderedMap::new();
        for (id, value) in old {
            let token = self.token();
            values.insert(
                id,
                Pick {
                    value,
                    sent_at: None,
                    token,
                },
            );
        }
        self.timers.clear();
        self.set_picks(&draft_id, values);
    }

    /// `expireEntry`: the draft session is gone; it is started again when needed.
    fn expire_entry(&mut self) {
        let Some(e) = &mut self.entry else { return };
        e.status = Status::Expired;
        e.session_id = None;
        self.unsend_picks();
    }

    /// `releasePromoted`: a model turn started in the draft session, so the daemon made it an
    /// ordinary session. The draft lets go of it without discarding it. Clicks already sent
    /// ran there; the rest wait for the session this draft creates.
    fn release_promoted(&mut self) {
        let Some(entry) = &self.entry else { return };
        let draft_id = entry.draft_id.clone();
        if let Some(picks) = &self.picks
            && picks.draft_id == draft_id
        {
            let mut kept = OrderedMap::new();
            let mut values = self.chosen_for(&draft_id);
            for (id, pick) in picks.values.iter() {
                if pick.sent_at.is_some() {
                    values.remove(id);
                } else {
                    kept.insert(id.clone(), pick.clone());
                }
            }
            if self.chosen.as_ref().is_some_and(|c| c.draft_id == draft_id) {
                self.chosen = Some(Chosen {
                    draft_id: draft_id.clone(),
                    values,
                });
            }
            self.timers.clear();
            self.set_picks(&draft_id, kept);
        }
        if let Some(e) = &mut self.entry {
            e.status = Status::Failed;
            e.session_id = None;
            e.failed_at = None;
            e.turn_started = true;
        }
    }

    /// `restartGoneDraft`: the daemon disposed the draft session without telling us (a request
    /// named it unknown, or a click did not run while the runtime shows another value): start
    /// it again and resend the clicks.
    fn restart_gone(&mut self, session: &str, now: Instant, out: &mut Vec<Effect>) {
        let Some(entry) = &self.entry else { return };
        if entry.session_id.as_deref() != Some(session) {
            return;
        }
        let target = Target {
            draft_id: entry.draft_id.clone(),
            directory: entry.directory.clone(),
        };
        self.expire_entry();
        // Should it still be there after all, it must not be left running beside the new one.
        out.push(Effect::Discard {
            session: session.to_owned(),
            directory: target.directory.clone(),
        });
        // A daemon that keeps dropping new draft sessions gets the failure backoff.
        if self
            .last_restart_at
            .is_some_and(|at| now.saturating_duration_since(at) < DRAFT_FAILURE_BACKOFF)
        {
            if let Some(e) = &mut self.entry {
                e.status = Status::Failed;
                e.failed_at = Some(now);
            }
            return;
        }
        self.last_restart_at = Some(now);
        self.ensure_into(target, now, out);
    }

    /// `restoreChosenPicks`: put back, as unsent clicks, chosen values a newly started draft
    /// session does not have (the old one expired or failed with them).
    fn restore_chosen_picks(&mut self, draft_id: &str, controls: &[ComposerControl]) {
        let mut values = self.current_picks(draft_id);
        let mut changed = false;
        for (id, value) in self.chosen_for(draft_id).iter() {
            if values.contains(id) {
                continue;
            }
            let Some(control) = controls.iter().find(|c| &c.id == id) else {
                continue;
            };
            if !has_value(control) || control_value(control) == *value {
                continue;
            }
            let token = self.token();
            values.insert(
                id.clone(),
                Pick {
                    value: value.clone(),
                    sent_at: None,
                    token,
                },
            );
            changed = true;
        }
        if changed {
            self.set_picks(draft_id, values);
        }
    }

    /// `followRuntimeControls`: the live draft session reported its controls again. One it
    /// changed on its own is what the draft now has, and one it removed is no longer chosen.
    /// One it declares only now gets the chosen value as a click.
    fn follow_runtime_controls(
        &mut self,
        draft_id: &str,
        previous: &[ComposerControl],
        controls: &[ComposerControl],
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        let values = self.chosen_for(draft_id);
        let picks = self.current_picks(draft_id);
        let mut next: Option<OrderedMap<ControlValue>> = None;
        let mut restored: Vec<(String, ControlValue)> = Vec::new();
        for (id, value) in values.iter() {
            if picks.contains(id) {
                continue;
            }
            let before = previous.iter().any(|c| &c.id == id);
            let control = controls.iter().find(|c| &c.id == id);
            let Some(control) = control.filter(|c| has_value(c)) else {
                if before {
                    next.get_or_insert_with(|| values.clone()).remove(id);
                }
                continue;
            };
            if control_value(control) == *value {
                continue;
            }
            if before {
                next.get_or_insert_with(|| values.clone())
                    .insert(id.clone(), control_value(control));
            } else {
                restored.push((id.clone(), value.clone()));
            }
        }
        if let Some(values) = next {
            self.chosen = Some(Chosen {
                draft_id: draft_id.to_owned(),
                values,
            });
        }
        if restored.is_empty() {
            return;
        }
        let mut merged = picks;
        for (id, value) in restored {
            let token = self.token();
            merged.insert(
                id,
                Pick {
                    value,
                    sent_at: None,
                    token,
                },
            );
        }
        self.set_picks(draft_id, merged);
        self.send_picks(now, out);
    }

    /// `sendPicks`: clicks run one after another (the daemon answers a second command while one
    /// runs with SESSION_BUSY).
    fn send_picks(&mut self, now: Instant, out: &mut Vec<Effect>) {
        if self.in_flight.is_some() {
            return;
        }
        self.drain(now, out);
    }

    /// `drainPicks`: send the draft's next waiting click to its ready runtime. Stops when one is
    /// out; `on_control_result` carries on.
    fn drain(&mut self, now: Instant, out: &mut Vec<Effect>) {
        loop {
            let Some(entry) = &self.entry else { return };
            if entry.status != Status::Ready {
                return;
            }
            let Some(session) = entry.session_id.clone() else {
                return;
            };
            let Some(picks) = &self.picks else { return };
            if picks.draft_id != entry.draft_id {
                return;
            }
            let Some((id, pick)) = picks
                .values
                .iter()
                .find(|(_, p)| p.sent_at.is_none())
                .map(|(id, p)| (id.clone(), p.clone()))
            else {
                return;
            };
            let draft_id = entry.draft_id.clone();
            let directory = entry.directory.clone();
            let control = entry
                .controls
                .as_ref()
                .and_then(|cs| cs.iter().find(|c| c.id == id))
                .cloned();
            // Gone from this folder's extensions, or already what was asked for.
            let Some(control) =
                control.filter(|c| !(has_value(c) && control_value(c) == pick.value))
            else {
                self.drop_pick(&draft_id, &id, Some(pick.token));
                continue;
            };
            let token = self.token();
            let mut values = self.current_picks(&draft_id);
            values.insert(
                id.clone(),
                Pick {
                    value: pick.value.clone(),
                    sent_at: Some(now),
                    token,
                },
            );
            self.set_picks(&draft_id, values);
            self.timers.push(PickTimer {
                token,
                at: now + PICK_PENDING,
                draft_id: draft_id.clone(),
                id: id.clone(),
            });
            self.in_flight = Some(InFlight {
                token,
                draft_id,
                session: session.clone(),
                id: id.clone(),
                label: control.label.clone(),
                valued: has_value(&control),
                value: pick.value.clone(),
            });
            out.push(Effect::RunControl {
                session,
                directory,
                id,
                value: pick.value,
                pick_token: token,
            });
            return;
        }
    }

    /// `settlePicks`: settle sent clicks the extension has now reported.
    fn settle_picks(&mut self, controls: &[ComposerControl]) {
        let Some(picks) = &self.picks else { return };
        let draft_id = picks.draft_id.clone();
        let sent: Vec<(String, Pick)> = picks
            .values
            .iter()
            .filter(|(_, p)| p.sent_at.is_some())
            .map(|(id, p)| (id.clone(), p.clone()))
            .collect();
        for (id, pick) in sent {
            let settled = match controls.iter().find(|c| c.id == id) {
                None => true,
                Some(c) => has_value(c) && control_value(c) == pick.value,
            };
            if settled {
                self.drop_pick(&draft_id, &id, Some(pick.token));
            }
        }
    }

    /// `pickDraftControl`: click a control in the draft. With a ready runtime it runs there at
    /// once; otherwise it waits (and is shown) until the runtime is ready or the session is
    /// created. An action needs a ready runtime.
    pub fn pick(
        &mut self,
        draft_id: &str,
        control: &ComposerControl,
        value: ControlValue,
        now: Instant,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let live = self
            .entry
            .as_ref()
            .filter(|e| e.draft_id == draft_id && e.status == Status::Ready);
        if !has_value(control) && live.is_none() {
            return out;
        }
        let current = self.current_picks(draft_id);
        if current
            .get(&control.id)
            .is_some_and(|p| p.sent_at.is_some())
        {
            return out;
        }
        if has_value(control) {
            // Back to the value the live draft session reported: nothing to ask for. A
            // remembered value (before it reported) is no proof: the click is kept.
            let back = live
                .and_then(|e| e.controls.as_ref())
                .and_then(|cs| cs.iter().find(|c| c.id == control.id))
                .is_some_and(|r| has_value(r) && control_value(r) == value);
            self.choose(draft_id, &control.id, value.clone());
            if back {
                self.drop_pick(draft_id, &control.id, None);
                return out;
            }
        }
        let token = self.token();
        let mut values = current;
        values.insert(
            control.id.clone(),
            Pick {
                value,
                sent_at: None,
                token,
            },
        );
        self.set_picks(draft_id, values);
        if let Some(e) = &self.entry
            && e.draft_id == draft_id
            && matches!(e.status, Status::Expired | Status::Failed)
        {
            let target = Target {
                draft_id: draft_id.to_owned(),
                directory: e.directory.clone(),
            };
            self.ensure_into(target, now, &mut out);
            return out;
        }
        self.send_picks(now, &mut out);
        out
    }

    /// `applyDraftControlPicks`, the part that is state: the controls to run on the session
    /// created from the draft, in order, before its first prompt. Clears the draft's clicks.
    ///
    /// When the send adopted the draft session (`adopted_session_id` is the created id), only
    /// clicks that never reached it run. Otherwise every value chosen in the draft runs where
    /// the new session reports another. The caller then, per `(id, value)`: skips it when
    /// [`needs_apply`] says the session's own control already has the value, else runs it
    /// (`runExtensionControl`, one at a time, no `value` for `ControlValue::None`); a run that
    /// failed, or did not run while [`applied`] is still false, is counted, and
    /// [`apply_failure_toast`] gives the toast.
    pub fn after_create(
        &mut self,
        draft_id: &str,
        created_id: &str,
        adopted_session_id: Option<&str>,
    ) -> Vec<(String, ControlValue)> {
        let adopted = adopted_session_id.is_some_and(|a| a == created_id);
        let mut wanted = if adopted {
            OrderedMap::new()
        } else {
            self.chosen_for(draft_id)
        };
        for (id, pick) in self.picks_for(draft_id).iter() {
            if pick.sent_at.is_none() || !adopted {
                wanted.insert(id.clone(), pick.value.clone());
            }
        }
        if self.picks.as_ref().is_some_and(|p| p.draft_id == draft_id) {
            self.picks = None;
            self.timers.retain(|t| t.draft_id != draft_id);
        }
        if self.chosen.as_ref().is_some_and(|c| c.draft_id == draft_id) {
            self.chosen = None;
        }
        wanted.0
    }

    // --------------------------------------------------- composer <-> runtime

    /// `pushComposerSelection`: send the composer's model and thinking to the draft runtime when
    /// they differ from its own.
    fn push_composer_selection(
        &mut self,
        now: Instant,
        composer: &dyn Composer,
        out: &mut Vec<Effect>,
    ) {
        let Some(entry) = &self.entry else { return };
        if entry.status != Status::Ready {
            return;
        }
        let Some(session) = entry.session_id.clone() else {
            return;
        };
        // An extension chose a model the composer cannot show: pushing the composer's would undo it.
        if entry.model_unlisted {
            return;
        }
        let directory = entry.directory.clone();
        let (entry_model, entry_thinking) = (entry.model.clone(), entry.thinking.clone());
        let (model, thinking) = composer.selection();
        if let Some(model) = model
            && !same_model(Some(&model), entry_model.as_ref())
        {
            let token = self.token();
            self.pushed_model = Some(Echo {
                key: model_key(&model),
                until: now + ECHO_TTL,
                token,
            });
            if let Some(e) = &mut self.entry {
                e.model = Some(model.clone());
            }
            out.push(Effect::SetModel {
                session: session.clone(),
                directory: directory.clone(),
                model,
                echo_token: token,
            });
        }
        if let Some(thinking) = thinking
            && Some(&thinking) != entry_thinking.as_ref()
        {
            let token = self.token();
            self.pushed_thinking = Some(Echo {
                key: thinking.as_str().to_owned(),
                until: now + ECHO_TTL,
                token,
            });
            if let Some(e) = &mut self.entry {
                e.thinking = Some(thinking.clone());
            }
            out.push(Effect::SetThinking {
                session,
                directory,
                thinking,
                echo_token: token,
            });
        }
    }

    /// The composer's model or thinking changed (the `useConfigStore.subscribe` callback).
    /// `model_changed`: the provider or model differs, which makes an unlisted runtime model the
    /// user's again; a model adopted from the runtime is listed and so already cleared the flag.
    /// Schedules the push, 300 ms after the last change.
    pub fn composer_changed(&mut self, model_changed: bool, now: Instant) {
        let Some(e) = &mut self.entry else { return };
        if e.model_unlisted && model_changed {
            e.model_unlisted = false;
        }
        if e.status == Status::Ready {
            self.push_at = Some(now + MODEL_PUSH_DELAY);
        }
    }

    /// `adoptRuntimeModel`: the runtime changed its model on its own (an extension's command):
    /// the composer follows.
    ///
    /// Deviation: React reads the composer after `setModel` to decide whether the runtime's
    /// thinking applies; the effects are not applied yet here, so the thinking is checked
    /// against the new model with `Composer::supports(new model, thinking)`.
    fn adopt_runtime_model(
        &mut self,
        model: ModelRef,
        now: Instant,
        composer: &dyn Composer,
        out: &mut Vec<Effect>,
    ) {
        if is_echo(&self.pushed_model, &model_key(&model), now) {
            self.pushed_model = None;
            if let Some(e) = &mut self.entry {
                e.model = Some(model);
                e.model_unlisted = false;
            }
            return;
        }
        let listed = composer.listed(&model);
        // Unlisted: the composer keeps showing its own model, but it must not be pushed back
        // over the extension's choice.
        let thinking = {
            let Some(e) = &mut self.entry else { return };
            e.model = Some(model.clone());
            e.model_unlisted = !listed;
            e.thinking.clone()
        };
        if !listed {
            return;
        }
        let (current_model, current_variant) = composer.selection();
        if current_model.as_ref() == Some(&model) {
            return;
        }
        out.push(Effect::SetComposerModel(model.clone()));
        // Pi reports a command's thinking change before its model change, so the thinking may
        // have been skipped as unsupported by the previous model. Take the runtime's now.
        if let Some(thinking) = thinking
            && current_variant.as_ref() != Some(&thinking)
            && composer.supports(&model, &thinking)
        {
            out.push(Effect::SetComposerThinking(thinking));
        }
    }

    /// `adoptRuntimeThinking`.
    fn adopt_runtime_thinking(
        &mut self,
        thinking: ThinkingLevel,
        now: Instant,
        composer: &dyn Composer,
        out: &mut Vec<Effect>,
    ) {
        if let Some(e) = &mut self.entry {
            e.thinking = Some(thinking.clone());
        }
        // The daemon reports one level per change: after a push, the next report is its answer,
        // the level asked for or the one the model clamped it to. Either way the slot is spent;
        // a clamped level is adopted.
        let echo = is_echo(&self.pushed_thinking, thinking.as_str(), now);
        self.pushed_thinking = None;
        if echo {
            return;
        }
        let (model, variant) = composer.selection();
        if variant.as_ref() == Some(&thinking) {
            return;
        }
        let Some(model) = model else { return };
        if !composer.supports(&model, &thinking) {
            return;
        }
        out.push(Effect::SetComposerThinking(thinking));
    }

    /// A model or thinking push failed (the `.catch` of `setSessionModel`/`setSessionThinking`).
    /// The send pushes the composer's selection again; nothing is lost. `gone` is
    /// `isSessionGone(error)`.
    pub fn on_push_failed(
        &mut self,
        kind: PushKind,
        echo_token: u64,
        session: &str,
        gone: bool,
        now: Instant,
    ) -> Vec<Effect> {
        let slot = match kind {
            PushKind::Model => &mut self.pushed_model,
            PushKind::Thinking => &mut self.pushed_thinking,
        };
        if slot.as_ref().is_some_and(|s| s.token == echo_token) {
            *slot = None;
        }
        let mut out = Vec::new();
        if gone {
            self.restart_gone(session, now, &mut out);
        }
        out
    }

    // --------------------------------------------------------------- events

    /// `subscribeDraftEvents.onEvent`: a draft session event (only `draft == Some(true)`
    /// envelopes are passed). While the session starts they are buffered (the last 64).
    pub fn on_event(
        &mut self,
        envelope: &EventEnvelope,
        now: Instant,
        composer: &dyn Composer,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if envelope.draft != Some(true) {
            return out;
        }
        if self
            .entry
            .as_ref()
            .is_some_and(|e| e.status == Status::Starting)
        {
            self.starting_buffer.push(envelope.clone());
            let extra = self
                .starting_buffer
                .len()
                .saturating_sub(MAX_STARTING_BUFFER);
            self.starting_buffer.drain(..extra);
            return out;
        }
        self.apply_event(envelope, now, composer, &mut out);
        out
    }

    /// `subscribeDraftEvents.onReset`: the daemon restarted or the server changed; the draft
    /// session is gone.
    pub fn on_reset(&mut self, _now: Instant) {
        self.generation += 1;
        self.starting_buffer.clear();
        // A new server or daemon may have draft sessions after all.
        if let Some(e) = &mut self.entry {
            e.unsupported = false;
        }
        self.expire_entry();
    }

    /// `applyDraftEvent`.
    fn apply_event(
        &mut self,
        envelope: &EventEnvelope,
        now: Instant,
        composer: &dyn Composer,
        out: &mut Vec<Effect>,
    ) {
        let Some(entry) = &self.entry else { return };
        if entry.session_id.as_deref() != Some(envelope.session_id.as_str()) {
            return;
        }
        let draft_id = entry.draft_id.clone();
        let directory = entry.directory.clone();
        let previous = entry.controls.clone().unwrap_or_default();
        match &envelope.event {
            Event::ExtensionControl(payload) => {
                let controls = apply_control_event(&previous, payload);
                self.take_controls(&draft_id, &directory, &previous, controls, now, out);
            }
            Event::SessionSnapshot(payload) => {
                // `Array.isArray`: a snapshot without the list changes nothing.
                let Some(controls) = payload.snapshot.extras.extension_controls.clone() else {
                    return;
                };
                self.take_controls(&draft_id, &directory, &previous, controls, now, out);
            }
            Event::SessionModel(payload) => {
                self.adopt_runtime_model(payload.model.clone(), now, composer, out);
            }
            Event::SessionThinking(payload) => {
                self.adopt_runtime_thinking(payload.thinking.clone(), now, composer, out);
            }
            // Busy without a command is a model turn: the daemon's last marked event for this
            // session, which is an ordinary one from here on.
            Event::SessionLifecycle(payload) => {
                if payload.state == LifecycleState::Busy && payload.command.is_none() {
                    self.release_promoted();
                }
            }
            // Idled out (the draft sat unused) or disposed by the daemon: it starts again when
            // needed, with the clicks it had.
            Event::SessionDeleted(_) => self.expire_entry(),
            _ => {}
        }
    }

    /// The shared tail of the `extension.control` and `session.snapshot` cases.
    fn take_controls(
        &mut self,
        draft_id: &str,
        directory: &str,
        previous: &[ComposerControl],
        controls: Vec<ComposerControl>,
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        if let Some(e) = &mut self.entry {
            e.controls = Some(controls.clone());
        }
        out.push(Effect::Remember {
            directory: directory.to_owned(),
            controls: controls.clone(),
        });
        self.follow_runtime_controls(draft_id, previous, &controls, now, out);
        self.settle_picks(&controls);
    }

    // ------------------------------------------------------------- lifetime

    /// `ensureDraftRuntime`: start the draft's session unless it has one (or is waiting out a
    /// failure). Needs no composer: its selection is read when the health answer arrives.
    pub fn ensure(&mut self, target: Target, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        self.ensure_into(target, now, &mut out);
        out
    }

    fn ensure_into(&mut self, target: Target, now: Instant, out: &mut Vec<Effect>) {
        let current = self.entry.clone();
        if let Some(c) = &current
            && c.draft_id == target.draft_id
            && c.directory == target.directory
        {
            if matches!(c.status, Status::Starting | Status::Ready)
                || c.unsupported
                || c.turn_started
            {
                return;
            }
            if c.status == Status::Failed
                && c.failed_at
                    .is_some_and(|at| now.saturating_duration_since(at) < DRAFT_FAILURE_BACKOFF)
            {
                return;
            }
        }
        if let Some(c) = &current
            && c.unsupported
        {
            // This server never has draft sessions; remember that for any draft.
            if let Some(e) = &mut self.entry {
                e.draft_id = target.draft_id;
                e.directory = target.directory;
            }
            return;
        }
        self.release_into(out);
        self.generation += 1;
        self.starting_buffer.clear();
        let kept_controls = current
            .filter(|c| c.draft_id == target.draft_id && c.directory == target.directory)
            .and_then(|c| c.controls);
        self.entry = Some(Entry {
            draft_id: target.draft_id,
            directory: target.directory,
            status: Status::Starting,
            session_id: None,
            controls: kept_controls,
            model: None,
            thinking: None,
            failed_at: None,
            unsupported: false,
            model_unlisted: false,
            turn_started: false,
        });
        out.push(Effect::Health {
            generation: self.generation,
        });
    }

    /// The answer to [`Effect::Health`] (`fetchPiRuntimeHealth`; `Err` when the call threw).
    pub fn on_health(
        &mut self,
        generation: u64,
        health: Result<RuntimeHealth, ()>,
        now: Instant,
        composer: &dyn Composer,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if generation != self.generation {
            return out;
        }
        let Some(entry) = &mut self.entry else {
            return out;
        };
        let health = match health {
            Ok(h) => h,
            Err(()) => {
                entry.status = Status::Failed;
                entry.failed_at = Some(now);
                return out;
            }
        };
        if health.state != RuntimeState::Ready {
            // An unreachable daemon reports no capabilities: that is a failure to retry, not
            // proof the server has no draft sessions.
            entry.status = Status::Failed;
            entry.failed_at = Some(now);
            return out;
        }
        if !health.has_capability(DRAFT_CAPABILITY) {
            entry.status = Status::Failed;
            entry.unsupported = true;
            entry.failed_at = Some(now);
            return out;
        }
        let directory = entry.directory.clone();
        let (model, thinking) = composer.selection();
        self.create_dirs.push((generation, directory.clone()));
        out.push(Effect::Create {
            generation,
            directory,
            model,
            thinking,
        });
        out
    }

    /// The answer to [`Effect::Create`] (`piClient.createSession`; `Err` when the call threw).
    pub fn on_created(
        &mut self,
        generation: u64,
        detail: Result<SessionDetailResponse, ()>,
        now: Instant,
        composer: &dyn Composer,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let asked = self
            .create_dirs
            .iter()
            .position(|(g, _)| *g == generation)
            .map(|at| self.create_dirs.remove(at).1);
        let current = generation == self.generation;
        let detail = match detail {
            Ok(d) => d,
            Err(()) => {
                if current && let Some(e) = &mut self.entry {
                    e.status = Status::Failed;
                    e.failed_at = Some(now);
                }
                return out;
            }
        };
        if !current {
            // A start that lands after its draft was released or replaced discards what it started.
            if let Some(directory) = asked.or_else(|| Some(detail.session.directory.clone())) {
                out.push(Effect::Discard {
                    session: detail.session.id.clone(),
                    directory,
                });
            }
            return out;
        }
        let Some(entry) = &self.entry else {
            return out;
        };
        let draft_id = entry.draft_id.clone();
        let directory = entry.directory.clone();
        let session_id = detail.session.id.clone();
        let controls = detail.extras.extension_controls.clone().unwrap_or_default();
        self.entry = Some(Entry {
            draft_id: draft_id.clone(),
            directory: directory.clone(),
            status: Status::Ready,
            session_id: Some(session_id.clone()),
            controls: Some(controls.clone()),
            model: detail.session.model.clone(),
            thinking: detail.session.thinking.clone(),
            failed_at: None,
            unsupported: false,
            model_unlisted: false,
            turn_started: false,
        });
        out.push(Effect::Remember {
            directory,
            controls: controls.clone(),
        });
        // Values chosen on a draft session that expired or failed go to this one.
        self.restore_chosen_picks(&draft_id, &controls);
        let buffered = std::mem::take(&mut self.starting_buffer);
        for event in &buffered {
            if event.session_id == session_id && (event.sequence as i64) > detail.last_sequence {
                self.apply_event(event, now, composer, &mut out);
            }
        }
        // The composer may have changed while it started.
        self.push_composer_selection(now, composer, &mut out);
        self.send_picks(now, &mut out);
        out
    }

    /// The answer to [`Effect::RunControl`]: `Ok(ran)` (`runExtensionControl`'s `ran`) or the error.
    pub fn on_control_result(
        &mut self,
        pick_token: PickToken,
        result: Result<bool, ControlError>,
        now: Instant,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        if self.in_flight.as_ref().map(|f| f.token) != Some(pick_token) {
            return out;
        }
        let Some(f) = self.in_flight.take() else {
            return out;
        };
        match result {
            Ok(ran) => {
                if !(ran && f.valued) {
                    if !ran && f.valued {
                        let reported = self
                            .entry
                            .as_ref()
                            .filter(|e| e.session_id.as_deref() == Some(f.session.as_str()))
                            .and_then(|e| e.controls.as_ref())
                            .and_then(|cs| cs.iter().find(|c| c.id == f.id));
                        // Not run, yet the runtime shows another value: the draft session is
                        // gone on the daemon.
                        if reported.is_some_and(|r| has_value(r) && control_value(r) != f.value) {
                            self.restart_gone(&f.session, now, &mut out);
                            return out;
                        }
                    }
                    self.drop_pick(&f.draft_id, &f.id, Some(f.token));
                }
            }
            Err(ControlError::Gone) => {
                self.restart_gone(&f.session, now, &mut out);
                return out;
            }
            Err(ControlError::Other) => {
                if self.drop_pick(&f.draft_id, &f.id, Some(f.token)) {
                    self.unchoose(&f.draft_id, &f.id);
                }
                out.push(Effect::Toast(format!("Could not change {}", f.label)));
            }
        }
        self.drain(now, &mut out);
        out
    }

    /// Fire what is due: sent clicks nobody confirmed within 8 s (`dropPick` + `unchoose`), and
    /// the debounced model/thinking push.
    pub fn tick(&mut self, now: Instant, composer: &dyn Composer) -> Vec<Effect> {
        let mut out = Vec::new();
        let mut due: Vec<PickTimer> = Vec::new();
        self.timers.retain(|t| {
            if t.at <= now {
                due.push(t.clone());
                false
            } else {
                true
            }
        });
        due.sort_by_key(|t| t.at);
        for t in due {
            if self.drop_pick(&t.draft_id, &t.id, Some(t.token)) {
                self.unchoose(&t.draft_id, &t.id);
            }
        }
        if self.push_at.is_some_and(|at| at <= now) {
            self.push_at = None;
            self.push_composer_selection(now, composer, &mut out);
        }
        out
    }

    /// `releaseDraftRuntime`: stop the draft's session (its draft closed, changed, or moved to
    /// another folder).
    pub fn release(&mut self) -> Vec<Effect> {
        let mut out = Vec::new();
        self.release_into(&mut out);
        out
    }

    fn release_into(&mut self, out: &mut Vec<Effect>) {
        let Some(entry) = self.entry.take() else {
            return;
        };
        self.generation += 1;
        self.starting_buffer.clear();
        self.push_at = None;
        // An unsupported server stays known as such.
        if entry.unsupported {
            self.entry = Some(Entry {
                status: Status::Failed,
                ..entry.clone()
            });
        }
        if let Some(session) = entry.session_id {
            out.push(Effect::Discard {
                session,
                directory: entry.directory,
            });
        }
    }

    /// `consumeDraftRuntime`: hand the draft's ready session to the send that creates the
    /// session, which adopts it. `None` when there is none for this draft and folder; a start
    /// still in flight is dropped (the returned effects discard what it had) and the send creates
    /// a session as usual.
    pub fn consume(
        &mut self,
        draft_id: &str,
        directory: Option<&str>,
    ) -> (Option<Consumed>, Vec<Effect>) {
        let Some(entry) = &self.entry else {
            return (None, Vec::new());
        };
        if entry.draft_id != draft_id {
            return (None, Vec::new());
        }
        if entry.status != Status::Ready
            || entry.session_id.is_none()
            || Some(entry.directory.as_str()) != directory
        {
            return (None, self.release());
        }
        let Some(entry) = self.entry.take() else {
            return (None, Vec::new());
        };
        self.generation += 1;
        self.starting_buffer.clear();
        self.push_at = None;
        let runtime_selection = match (&entry.model, entry.model_unlisted) {
            (Some(model), true) => Some((model.clone(), entry.thinking.clone())),
            _ => None,
        };
        (
            entry.session_id.map(|session_id| Consumed {
                session_id,
                runtime_selection,
            }),
            Vec::new(),
        )
    }
}

/// `applyDraftControlPicks`: the created session already shows the wanted value, so the run is
/// skipped (`before` is its control, from the session store).
pub fn needs_apply(before: Option<&ComposerControl>, value: &ControlValue) -> bool {
    !before.is_some_and(|c| has_value(c) && control_value(c) == *value)
}

/// `applyDraftControlPicks`: after a run that did not run, the value is applied when the session
/// shows it anyway (`after` is its control, re-read).
pub fn applied(after: Option<&ComposerControl>, value: &ControlValue) -> bool {
    after.is_some_and(|c| has_value(c) && control_value(c) == *value)
}

/// `applyDraftControlPicks`: the toast for `failed` controls, if any.
pub fn apply_failure_toast(failed: usize) -> Option<&'static str> {
    match failed {
        0 => None,
        1 => Some("Could not apply a composer control to this session"),
        _ => Some("Could not apply some composer controls to this session"),
    }
}

// ---------------------------------------------------------------------------
// Remembered controls (`rememberedControls.ts`)
// ---------------------------------------------------------------------------

/// Folders kept; the least recently seen go first.
pub const MAX_FOLDERS: usize = 40;
const MAX_CONTROLS: usize = 16;

fn is_string(value: &str, max: usize) -> bool {
    !value.is_empty() && value.encode_utf16().count() <= max
}

fn optional_string(value: &Option<String>, max: usize) -> bool {
    value.as_deref().is_none_or(|v| is_string(v, max))
}

/// `isRememberedControl`: a stored control is used only when it still has the shape the
/// composer draws.
pub fn is_remembered_control(control: &ComposerControl) -> bool {
    if !is_string(&control.id, 64) || !is_string(&control.label, 80) {
        return false;
    }
    if !optional_string(&control.description, 400) || !optional_string(&control.icon, 64) {
        return false;
    }
    match &control.kind {
        ComposerControlKind::Toggle { command, .. } | ComposerControlKind::Action { command } => {
            is_string(command, 200)
        }
        ComposerControlKind::Menu { items } => {
            if items.is_empty() || items.len() > 23 {
                return false;
            }
            items.iter().all(|entry| match entry {
                ComposerControlMenuEntry::Separator(s) => s.separator,
                ComposerControlMenuEntry::Item(item) => {
                    is_string(&item.id, 64)
                        && is_string(&item.label, 80)
                        && is_string(&item.command, 200)
                        && optional_string(&item.description, 400)
                }
            })
        }
        ComposerControlKind::Cycle { options, value } => {
            (2..=12).contains(&options.len())
                && options.iter().all(|o| {
                    is_string(&o.value, 64) && is_string(&o.label, 80) && is_string(&o.command, 200)
                })
                && optional_string(value, 64)
        }
        ComposerControlKind::Unknown => false,
    }
}

/// The composer controls a folder's Pi extensions last declared, per folder. A new-session
/// draft draws them while its draft session starts, then the runtime's own controls replace
/// them. Only a picture of the last state: a click on one waits for the runtime and runs there.
///
/// Persisted by the caller as [`Remembered::to_json`] / [`Remembered::from_json`]. Keyed by
/// folder only (React keys by server and folder; native has one server per connection).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Remembered {
    /// Folder -> (controls, when last seen in epoch ms).
    folders: BTreeMap<String, (Vec<ComposerControl>, u64)>,
}

impl Remembered {
    pub fn new() -> Self {
        Self::default()
    }

    /// `readRememberedControls`: what the folder's extensions last declared, or none.
    pub fn read(&self, directory: &str) -> &[ComposerControl] {
        if directory.is_empty() {
            return &[];
        }
        self.folders
            .get(directory)
            .map_or(&[], |(c, _)| c.as_slice())
    }

    /// `rememberControls`: a draft session's set is authoritative, empty included (an extension
    /// removed since). An open session's set is remembered only when it has controls. Returns
    /// whether anything changed (so the caller persists).
    pub fn remember(
        &mut self,
        directory: &str,
        controls: &[ComposerControl],
        authoritative: bool,
        at_ms: u64,
    ) -> bool {
        if directory.is_empty() || (!authoritative && controls.is_empty()) {
            return false;
        }
        let next: Vec<ComposerControl> = controls
            .iter()
            .filter(|c| is_remembered_control(c))
            .take(MAX_CONTROLS)
            .cloned()
            .collect();
        if self
            .folders
            .get(directory)
            .is_some_and(|(prev, _)| *prev == next)
        {
            return false;
        }
        self.folders.insert(directory.to_owned(), (next, at_ms));
        self.evict();
        true
    }

    /// `writeAll`: keep the most recently seen folders only.
    fn evict(&mut self) {
        if self.folders.len() <= MAX_FOLDERS {
            return;
        }
        let mut by_age: Vec<(String, u64)> = self
            .folders
            .iter()
            .map(|(k, (_, at))| (k.clone(), *at))
            .collect();
        by_age.sort_by_key(|a| std::cmp::Reverse(a.1));
        for (key, _) in by_age.into_iter().skip(MAX_FOLDERS) {
            self.folders.remove(&key);
        }
    }

    /// The storage shape: `{ "<folder>": { "controls": [..], "at": <ms> } }`.
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        for (dir, (controls, at)) in &self.folders {
            map.insert(
                dir.clone(),
                serde_json::json!({ "controls": controls, "at": at }),
            );
        }
        Value::Object(map)
    }

    /// `readAll`: malformed controls, entries and storage are dropped, never an error.
    pub fn from_json(value: &Value) -> Self {
        let mut out = Self::new();
        let Some(map) = value.as_object() else {
            return out;
        };
        for (dir, entry) in map {
            let Some(controls) = entry.get("controls").and_then(Value::as_array) else {
                continue;
            };
            let Some(at) = entry
                .get("at")
                .and_then(Value::as_f64)
                .filter(|a| a.is_finite())
            else {
                continue;
            };
            let controls = controls
                .iter()
                .filter_map(|c| serde_json::from_value::<ComposerControl>(c.clone()).ok())
                .filter(is_remembered_control)
                .take(MAX_CONTROLS)
                .collect();
            out.folders
                .insert(dir.clone(), (controls, at.max(0.0) as u64));
        }
        out.evict();
        out
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use pc_protocol::extension::ComposerControlOption;
    use serde_json::json;

    // ---- fixtures

    fn mode(value: &str) -> ComposerControl {
        ComposerControl {
            id: "mode".into(),
            label: "Mode".into(),
            description: None,
            icon: None,
            kind: ComposerControlKind::Cycle {
                options: vec![
                    ComposerControlOption {
                        value: "economy".into(),
                        label: "Economy".into(),
                        command: "economy".into(),
                    },
                    ComposerControlOption {
                        value: "balance".into(),
                        label: "Balance".into(),
                        command: "balance".into(),
                    },
                ],
                value: Some(value.into()),
            },
        }
    }

    fn plan(value: bool) -> ComposerControl {
        ComposerControl {
            id: "plan".into(),
            label: "Plan".into(),
            description: None,
            icon: None,
            kind: ComposerControlKind::Toggle {
                value,
                command: "plan".into(),
            },
        }
    }

    fn action() -> ComposerControl {
        ComposerControl {
            id: "go".into(),
            label: "Go".into(),
            description: None,
            icon: None,
            kind: ComposerControlKind::Action {
                command: "go".into(),
            },
        }
    }

    fn text(v: &str) -> ControlValue {
        ControlValue::Text(v.into())
    }

    fn model_ref(id: &str) -> ModelRef {
        ModelRef {
            provider_id: "p".into(),
            model_id: id.into(),
        }
    }

    fn level(s: &str) -> ThinkingLevel {
        ThinkingLevel::from_wire(s)
    }

    /// `m3` thinks only at max, as some models do.
    struct Fake {
        model: ModelRef,
        variant: Option<ThinkingLevel>,
    }

    impl Composer for Fake {
        fn selection(&self) -> (Option<ModelRef>, Option<ThinkingLevel>) {
            (Some(self.model.clone()), self.variant.clone())
        }
        fn listed(&self, model: &ModelRef) -> bool {
            model.provider_id == "p" && ["m1", "m2", "m3"].contains(&model.model_id.as_str())
        }
        fn supports(&self, model: &ModelRef, thinking: &ThinkingLevel) -> bool {
            let variants: &[&str] = match model.model_id.as_str() {
                "m1" | "m2" => &["off", "low", "high"],
                "m3" => &["max"],
                _ => &[],
            };
            variants.contains(&thinking.as_str())
        }
    }

    fn detail(id: &str, controls: &[ComposerControl]) -> SessionDetailResponse {
        serde_json::from_value(json!({
            "session": {
                "id": id, "directory": "/work", "createdAt": 1, "updatedAt": 1,
                "model": { "providerId": "p", "modelId": "m1" }, "thinking": "low"
            },
            "messages": [],
            "lastSequence": 5,
            "isStreaming": false,
            "lifecycle": "idle",
            "extensionControls": controls,
        }))
        .unwrap()
    }

    fn health(capabilities: &[&str]) -> RuntimeHealth {
        serde_json::from_value(json!({
            "protocolVersion": 1, "state": "ready", "capabilities": capabilities
        }))
        .unwrap()
    }

    fn event_at(name: &str, payload: Value, session: &str, sequence: u64) -> EventEnvelope {
        EventEnvelope {
            protocol_version: 1,
            kind: "event".into(),
            sequence,
            session_id: session.into(),
            directory: "/work".into(),
            stream_epoch: None,
            stream: None,
            cursor: None,
            draft: Some(true),
            event: Event::decode(name, &payload),
        }
    }

    fn control_event(control: &ComposerControl) -> EventEnvelope {
        event_at(
            "extension.control",
            json!({ "control": control }),
            "pi-draft",
            9,
        )
    }

    fn target() -> Target {
        Target {
            draft_id: "draft-1".into(),
            directory: "/work".into(),
        }
    }

    /// The runtime, a fake composer, a clock, and every effect it returned (the caller's job,
    /// minus the IO, which the test answers by hand).
    struct Rig {
        rt: DraftRuntime,
        composer: Fake,
        now: Instant,
        log: Vec<Effect>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                rt: DraftRuntime::new(),
                composer: Fake {
                    model: model_ref("m1"),
                    variant: Some(level("low")),
                },
                now: Instant::now(),
                log: Vec::new(),
            }
        }

        /// Record effects, applying composer changes the way the shell does (and telling the
        /// runtime, like the config subscription).
        fn take(&mut self, effects: Vec<Effect>) -> Vec<Effect> {
            for effect in &effects {
                match effect {
                    Effect::SetComposerModel(m) => {
                        self.composer.model = m.clone();
                        self.rt.composer_changed(true, self.now);
                    }
                    Effect::SetComposerThinking(t) => {
                        self.composer.variant = Some(t.clone());
                        self.rt.composer_changed(false, self.now);
                    }
                    _ => {}
                }
            }
            self.log.extend(effects.iter().cloned());
            effects
        }

        fn gen_(&self) -> u64 {
            self.rt.generation
        }

        fn ensure(&mut self) -> Vec<Effect> {
            let fx = self.rt.ensure(target(), self.now);
            self.take(fx)
        }

        fn ensure_for(&mut self, draft: &str) -> Vec<Effect> {
            let fx = self.rt.ensure(
                Target {
                    draft_id: draft.into(),
                    directory: "/work".into(),
                },
                self.now,
            );
            self.take(fx)
        }

        fn health(&mut self, h: Result<RuntimeHealth, ()>) -> Vec<Effect> {
            let g = self.gen_();
            let fx = self.rt.on_health(g, h, self.now, &self.composer);
            self.take(fx)
        }

        fn created(&mut self, d: SessionDetailResponse) -> Vec<Effect> {
            let g = self.gen_();
            let fx = self.rt.on_created(g, Ok(d), self.now, &self.composer);
            self.take(fx)
        }

        /// A whole successful start.
        fn start_with(&mut self, session: &str, controls: &[ComposerControl]) -> Vec<Effect> {
            self.ensure();
            self.health(Ok(health(&[DRAFT_CAPABILITY])));
            self.created(detail(session, controls))
        }

        fn start(&mut self) -> Vec<Effect> {
            self.start_with("pi-draft", &[mode("economy")])
        }

        fn event(&mut self, e: EventEnvelope) -> Vec<Effect> {
            let fx = self.rt.on_event(&e, self.now, &self.composer);
            self.take(fx)
        }

        fn ev(&mut self, name: &str, payload: Value) -> Vec<Effect> {
            self.event(event_at(name, payload, "pi-draft", 9))
        }

        fn pick(&mut self, c: &ComposerControl, v: ControlValue) -> Vec<Effect> {
            let fx = self.rt.pick("draft-1", c, v, self.now);
            self.take(fx)
        }

        fn result(&mut self, token: PickToken, r: Result<bool, ControlError>) -> Vec<Effect> {
            let fx = self.rt.on_control_result(token, r, self.now);
            self.take(fx)
        }

        fn advance(&mut self, ms: u64) -> Vec<Effect> {
            self.now += Duration::from_millis(ms);
            let fx = self.rt.tick(self.now, &self.composer);
            self.take(fx)
        }

        fn set_model(&mut self, id: &str) {
            self.composer.model = model_ref(id);
            self.rt.composer_changed(true, self.now);
        }

        fn set_variant(&mut self, v: &str) {
            self.composer.variant = Some(level(v));
            self.rt.composer_changed(false, self.now);
        }

        fn entry(&self) -> &Entry {
            self.rt.entry.as_ref().expect("an entry")
        }
    }

    fn run_of(effects: &[Effect]) -> Option<(String, String, ControlValue, PickToken)> {
        effects.iter().find_map(|e| match e {
            Effect::RunControl {
                session,
                id,
                value,
                pick_token,
                ..
            } => Some((session.clone(), id.clone(), value.clone(), *pick_token)),
            _ => None,
        })
    }

    fn runs(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, Effect::RunControl { .. }))
            .count()
    }

    fn discards(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Discard { session, .. } => Some(session.clone()),
                _ => None,
            })
            .collect()
    }

    fn pushes(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, Effect::SetModel { .. } | Effect::SetThinking { .. }))
            .count()
    }

    // ---- draftRuntimeTargetOf

    #[test]
    fn target_starts_for_an_open_draft_in_its_folder_or_the_current_one() {
        assert_eq!(
            target_of(true, "draft-1", None, false, Some("/work")),
            Some(target())
        );
        assert_eq!(
            target_of(true, "draft-1", Some("/other"), false, Some("/work"))
                .unwrap()
                .directory,
            "/other"
        );
        // An empty override is falsy in React: the default folder is used.
        assert_eq!(
            target_of(true, "draft-1", Some(""), false, Some("/work")),
            Some(target())
        );
    }

    #[test]
    fn target_none_for_closed_fork_worktree_or_branch_and_no_folder() {
        assert_eq!(
            target_of(false, "draft-1", None, false, Some("/work")),
            None
        );
        assert_eq!(target_of(true, "draft-1", None, true, Some("/work")), None);
        assert_eq!(target_of(true, "draft-1", None, false, None), None);
        assert_eq!(target_of(true, "", None, false, Some("/work")), None);
    }

    // ---- applyControlEvent

    #[test]
    fn control_event_replaces_in_place_adds_at_the_end_and_removes() {
        let start = vec![mode("economy"), plan(false)];
        let replace = ControlPayload {
            control: Some(mode("balance")),
            id: None,
            removed: None,
        };
        assert_eq!(
            apply_control_event(&start, &replace),
            vec![mode("balance"), plan(false)]
        );
        let add = ControlPayload {
            control: Some(action()),
            id: None,
            removed: None,
        };
        let mut added = start.clone();
        added.push(action());
        assert_eq!(apply_control_event(&start, &add), added);
        let remove = ControlPayload {
            control: None,
            id: Some("mode".into()),
            removed: Some(true),
        };
        assert_eq!(apply_control_event(&start, &remove), vec![plan(false)]);
    }

    // ---- lifetime

    #[test]
    fn starts_a_draft_session_with_the_composers_model_and_keeps_its_controls() {
        let mut rig = Rig::new();
        let fx = rig.ensure();
        assert_eq!(fx, vec![Effect::Health { generation: 1 }]);
        let fx = rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        assert_eq!(
            fx,
            vec![Effect::Create {
                generation: 1,
                directory: "/work".into(),
                model: Some(model_ref("m1")),
                thinking: Some(level("low")),
            }]
        );
        let fx = rig.created(detail("pi-draft", &[mode("economy")]));
        assert_eq!(
            fx,
            vec![Effect::Remember {
                directory: "/work".into(),
                controls: vec![mode("economy")]
            }]
        );
        let e = rig.entry();
        assert_eq!(e.status, Status::Ready);
        assert_eq!(e.session_id.as_deref(), Some("pi-draft"));
        assert_eq!(e.controls, Some(vec![mode("economy")]));
        assert!(rig.rt.ensure(target(), rig.now).is_empty());
    }

    #[test]
    fn server_without_draft_sessions_is_never_asked_until_server_or_daemon_changes() {
        let mut rig = Rig::new();
        rig.ensure();
        assert!(rig.health(Ok(health(&[]))).is_empty());
        assert_eq!(rig.entry().status, Status::Failed);
        assert!(rig.entry().unsupported);
        assert!(rig.ensure_for("draft-2").is_empty());

        rig.rt.on_reset(rig.now);
        assert!(!rig.entry().unsupported);
        let fx = rig.ensure_for("draft-2");
        assert_eq!(fx.len(), 1);
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.created(detail("pi-draft", &[mode("economy")]));
        assert_eq!(rig.entry().status, Status::Ready);
    }

    #[test]
    fn unreachable_daemon_is_a_failure_to_retry_not_an_unsupported_server() {
        let mut rig = Rig::new();
        rig.ensure();
        let unavailable: RuntimeHealth =
            serde_json::from_value(json!({ "protocolVersion": 1, "state": "unavailable" }))
                .unwrap();
        rig.health(Ok(unavailable));
        assert_eq!(rig.entry().status, Status::Failed);
        assert!(!rig.entry().unsupported);
        assert_eq!(rig.rt.failed_at(), Some(rig.now));
    }

    #[test]
    fn failed_start_waits_out_the_backoff_then_retries() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Err(()));
        assert_eq!(rig.rt.retry_at(), Some(rig.now + DRAFT_FAILURE_BACKOFF));
        rig.now += Duration::from_secs(29);
        assert!(rig.ensure().is_empty());
        rig.now += Duration::from_secs(2);
        assert_eq!(rig.ensure().len(), 1);
        assert_eq!(rig.entry().status, Status::Starting);
    }

    #[test]
    fn releasing_discards_and_a_start_landing_after_release_is_discarded_too() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.rt.release();
        assert_eq!(
            fx,
            vec![Effect::Discard {
                session: "pi-draft".into(),
                directory: "/work".into()
            }]
        );
        assert!(rig.rt.entry.is_none());

        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let late = rig.gen_();
        assert!(rig.rt.release().is_empty());
        let fx = rig
            .rt
            .on_created(late, Ok(detail("pi-late", &[])), rig.now, &rig.composer);
        assert_eq!(
            fx,
            vec![Effect::Discard {
                session: "pi-late".into(),
                directory: "/work".into()
            }]
        );
        assert!(rig.rt.entry.is_none());
    }

    #[test]
    fn failed_start_is_failed_not_a_draft_without_controls() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let g = rig.gen_();
        rig.rt.on_created(g, Err(()), rig.now, &rig.composer);
        let e = rig.entry();
        assert_eq!(e.status, Status::Failed);
        assert!(e.session_id.is_none());
        assert!(e.controls.is_none());
    }

    #[test]
    fn follows_events_controls_expiry_and_a_daemon_restart() {
        let mut rig = Rig::new();
        rig.start();
        rig.event(control_event(&mode("balance")));
        assert_eq!(rig.entry().controls, Some(vec![mode("balance")]));
        rig.event(event_at(
            "extension.control",
            json!({ "control": mode("economy") }),
            "someone-else",
            9,
        ));
        assert_eq!(rig.entry().controls, Some(vec![mode("balance")]));
        rig.ev("session.deleted", json!({}));
        assert_eq!(rig.entry().status, Status::Expired);
        assert!(rig.entry().session_id.is_none());
        assert_eq!(rig.entry().controls, Some(vec![mode("balance")]));

        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.created(detail("pi-draft", &[mode("economy")]));
        assert_eq!(rig.entry().status, Status::Ready);
        rig.rt.on_reset(rig.now);
        assert_eq!(rig.entry().status, Status::Expired);
        assert!(rig.entry().session_id.is_none());
    }

    #[test]
    fn a_reset_during_a_start_discards_what_it_started() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let g = rig.gen_();
        rig.rt.on_reset(rig.now);
        let fx = rig
            .rt
            .on_created(g, Ok(detail("pi-old", &[])), rig.now, &rig.composer);
        assert_eq!(discards(&fx), vec!["pi-old".to_owned()]);
    }

    #[test]
    fn applies_events_that_arrived_while_it_started() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.event(event_at(
            "extension.control",
            json!({ "control": mode("balance") }),
            "pi-draft",
            6,
        ));
        rig.event(event_at(
            "extension.control",
            json!({ "control": mode("economy") }),
            "pi-draft",
            4,
        ));
        rig.created(detail("pi-draft", &[mode("economy")]));
        assert_eq!(rig.entry().controls, Some(vec![mode("balance")]));
    }

    #[test]
    fn the_starting_buffer_keeps_the_last_64() {
        let mut rig = Rig::new();
        rig.ensure();
        for sequence in 10..110 {
            rig.event(event_at(
                "session.thinking",
                json!({ "thinking": "high" }),
                "pi-draft",
                sequence,
            ));
        }
        assert_eq!(rig.rt.starting_buffer.len(), 64);
        assert_eq!(rig.rt.starting_buffer[0].sequence, 46);
        assert_eq!(rig.rt.starting_buffer[63].sequence, 109);
    }

    // ---- clicks

    #[test]
    fn a_click_before_ready_waits_then_runs_there_and_shows_until_confirmed() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let fx = rig.pick(&mode("economy"), text("balance"));
        assert!(fx.is_empty());
        assert_eq!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .map(|p| p.value.clone()),
            Some(text("balance"))
        );
        assert!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .unwrap()
                .sent_at
                .is_none()
        );

        let fx = rig.created(detail("pi-draft", &[mode("economy")]));
        // The draft's folder routes it.
        assert!(matches!(
            fx.last(),
            Some(Effect::RunControl { session, directory, id, value, .. })
                if session == "pi-draft" && directory == "/work" && id == "mode" && *value == text("balance")
        ));
        assert!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .unwrap()
                .sent_at
                .is_some()
        );
        rig.event(control_event(&mode("balance")));
        assert!(rig.rt.picks_for("draft-1").is_empty());
        assert!(rig.rt.picks.is_none());
    }

    #[test]
    fn clicking_back_to_the_reported_value_asks_for_nothing() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        assert_eq!(runs(&fx), 1);
        // Settled by the extension's report, then back again.
        rig.event(control_event(&mode("balance")));
        rig.pick(&mode("balance"), text("economy"));
        assert_eq!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .map(|p| p.value.clone()),
            Some(text("economy"))
        );
        // And a click on the value the session shows is dropped, not queued.
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("economy"));
        assert!(fx.is_empty());
        assert!(rig.rt.picks.is_none());
    }

    #[test]
    fn a_click_on_a_remembered_value_is_kept_it_is_no_proof_of_the_sessions() {
        let mut rig = Rig::new();
        rig.pick(&mode("economy"), text("economy"));
        assert_eq!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .map(|p| p.value.clone()),
            Some(text("economy"))
        );
        let wanted = rig.rt.after_create("draft-1", "pi-created", None);
        assert_eq!(wanted, vec![("mode".to_owned(), text("economy"))]);
        // The created session shows balance: it needs the click.
        assert!(needs_apply(Some(&mode("balance")), &text("economy")));
    }

    #[test]
    fn an_action_needs_a_ready_draft_session() {
        let mut rig = Rig::new();
        let fx = rig.pick(&action(), ControlValue::None);
        assert!(fx.is_empty());
        assert!(rig.rt.picks.is_none());
        // With one it runs, valueless.
        rig.start_with("pi-draft", &[action()]);
        let fx = rig.pick(&action(), ControlValue::None);
        assert!(matches!(
            fx.as_slice(),
            [Effect::RunControl { id, value: ControlValue::None, .. }] if id == "go"
        ));
    }

    #[test]
    fn a_send_adopts_it_only_when_ready_in_the_same_folder() {
        let mut rig = Rig::new();
        rig.start();
        let (consumed, fx) = rig.rt.consume("draft-1", Some("/elsewhere"));
        assert!(consumed.is_none());
        assert_eq!(discards(&fx), vec!["pi-draft".to_owned()]);

        rig.start();
        let (consumed, fx) = rig.rt.consume("draft-1", Some("/work"));
        assert_eq!(
            consumed,
            Some(Consumed {
                session_id: "pi-draft".into(),
                runtime_selection: None
            })
        );
        assert!(fx.is_empty());
        assert!(rig.rt.entry.is_none());
        // Another draft's entry is left alone.
        rig.start();
        let (consumed, fx) = rig.rt.consume("draft-9", Some("/work"));
        assert!(consumed.is_none() && fx.is_empty());
        assert!(rig.rt.entry.is_some());
    }

    #[test]
    fn a_start_still_in_flight_is_dropped_by_the_send() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let g = rig.gen_();
        let (consumed, fx) = rig.rt.consume("draft-1", Some("/work"));
        assert!(consumed.is_none() && fx.is_empty());
        let fx = rig
            .rt
            .on_created(g, Ok(detail("pi-late", &[])), rig.now, &rig.composer);
        assert_eq!(discards(&fx), vec!["pi-late".to_owned()]);
    }

    #[test]
    fn clicks_that_never_reached_a_draft_session_run_on_the_created_one() {
        let mut rig = Rig::new();
        rig.pick(&mode("economy"), text("balance"));
        let wanted = rig.rt.after_create("draft-1", "pi-created", None);
        assert_eq!(wanted, vec![("mode".to_owned(), text("balance"))]);
        assert!(rig.rt.picks.is_none());
        assert!(rig.rt.chosen.is_none());
        assert_eq!(
            apply_failure_toast(1),
            Some("Could not apply a composer control to this session")
        );
        assert_eq!(
            apply_failure_toast(2),
            Some("Could not apply some composer controls to this session")
        );
        assert_eq!(apply_failure_toast(0), None);
    }

    #[test]
    fn a_click_that_did_not_run_and_is_still_not_set_counts_as_failed() {
        assert!(!applied(Some(&mode("economy")), &text("balance")));
        assert!(applied(Some(&mode("balance")), &text("balance")));
        assert!(!applied(None, &text("balance")));
        assert!(!needs_apply(Some(&mode("balance")), &text("balance")));
        assert!(needs_apply(None, &text("balance")));
    }

    // ---- model and thinking

    #[test]
    fn the_composer_follows_a_model_the_runtime_changed() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.ev(
            "session.model",
            json!({ "model": { "providerId": "p", "modelId": "m2" } }),
        );
        assert_eq!(fx[0], Effect::SetComposerModel(model_ref("m2")));
        assert_eq!(rig.composer.model, model_ref("m2"));
        rig.ev("session.thinking", json!({ "thinking": "high" }));
        assert_eq!(rig.composer.variant, Some(level("high")));

        // An unknown model never replaces the composer's.
        let fx = rig.ev(
            "session.model",
            json!({ "model": { "providerId": "unknown", "modelId": "unknown" } }),
        );
        assert!(fx.is_empty());
        assert_eq!(rig.composer.model, model_ref("m2"));
    }

    #[test]
    fn a_mode_that_changes_model_and_thinking_moves_both_even_from_a_model_without_that_thinking() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m3");
        rig.set_variant("max");
        // Pi reports the thinking first: m3 cannot take it yet.
        let fx = rig.ev("session.thinking", json!({ "thinking": "low" }));
        assert!(fx.is_empty());
        assert_eq!(rig.composer.variant, Some(level("max")));
        rig.ev(
            "session.model",
            json!({ "model": { "providerId": "p", "modelId": "m2" } }),
        );
        assert_eq!(rig.composer.model, model_ref("m2"));
        assert_eq!(rig.composer.variant, Some(level("low")));
        // Nothing is pushed back: the composer now matches the runtime.
        let fx = rig.advance(350);
        assert_eq!(pushes(&fx), 0);
    }

    #[test]
    fn a_model_picked_in_the_draft_reaches_its_runtime_and_its_echo_changes_nothing() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m2");
        assert!(rig.advance(299).is_empty());
        let fx = rig.advance(1);
        assert!(matches!(
            fx.as_slice(),
            [Effect::SetModel { session, directory, model, .. }]
                if session == "pi-draft" && directory == "/work" && *model == model_ref("m2")
        ));
        // Its echo changes nothing.
        rig.set_model("m1");
        let fx = rig.ev(
            "session.model",
            json!({ "model": { "providerId": "p", "modelId": "m2" } }),
        );
        assert!(fx.is_empty());
        assert_eq!(rig.composer.model, model_ref("m1"));
    }

    #[test]
    fn the_push_debounces_to_the_last_change() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m2");
        rig.advance(200);
        rig.set_model("m1");
        // m1 is the runtime's own model: nothing to push once the debounce ends.
        assert!(rig.advance(299).is_empty());
        assert_eq!(pushes(&rig.advance(1)), 0);
        assert_eq!(rig.rt.next_deadline(), None);
    }

    #[test]
    fn a_thinking_echo_the_runtime_clamped_does_not_swallow_a_later_change_of_its_own() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_variant("high");
        let fx = rig.advance(350);
        assert!(
            matches!(fx.as_slice(), [Effect::SetThinking { thinking, .. }] if *thinking == level("high"))
        );
        // Clamped: the answer carries another level, which the composer takes.
        rig.ev("session.thinking", json!({ "thinking": "off" }));
        assert_eq!(rig.composer.variant, Some(level("off")));
        // A runtime change to high later is the runtime's own.
        rig.ev("session.thinking", json!({ "thinking": "high" }));
        assert_eq!(rig.composer.variant, Some(level("high")));
    }

    #[test]
    fn an_echo_older_than_five_seconds_is_the_runtimes_own_change() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m2");
        rig.advance(300);
        rig.set_model("m1");
        rig.now += Duration::from_secs(6);
        let fx = rig.ev(
            "session.model",
            json!({ "model": { "providerId": "p", "modelId": "m2" } }),
        );
        assert_eq!(fx[0], Effect::SetComposerModel(model_ref("m2")));
    }

    #[test]
    fn an_unlisted_model_an_extension_set_is_not_undone_by_the_composer_or_the_send() {
        let mut rig = Rig::new();
        rig.start();
        rig.ev(
            "session.model",
            json!({ "model": { "providerId": "ext", "modelId": "secret" } }),
        );
        assert!(rig.rt.model_unlisted());
        rig.set_variant("high");
        let fx = rig.advance(350);
        assert_eq!(pushes(&fx), 0);
        let (consumed, _) = rig.rt.consume("draft-1", Some("/work"));
        assert_eq!(
            consumed,
            Some(Consumed {
                session_id: "pi-draft".into(),
                runtime_selection: Some((
                    ModelRef {
                        provider_id: "ext".into(),
                        model_id: "secret".into()
                    },
                    Some(level("low"))
                )),
            })
        );

        // A model the user picks clears it.
        rig.ensure_for("draft-2");
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.created(detail("pi-draft", &[mode("economy")]));
        rig.ev(
            "session.model",
            json!({ "model": { "providerId": "ext", "modelId": "secret" } }),
        );
        assert!(rig.rt.model_unlisted());
        rig.set_model("m2");
        assert!(!rig.rt.model_unlisted());
    }

    #[test]
    fn the_composer_selection_changed_while_it_started_is_pushed_once_ready() {
        let mut rig = Rig::new();
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.set_model("m2");
        let fx = rig.created(detail("pi-draft", &[mode("economy")]));
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::SetModel { model, .. } if *model == model_ref("m2")))
        );
    }

    // ---- value chosen, restarts, promotion

    #[test]
    fn a_value_chosen_on_a_draft_session_that_expired_is_sent_to_the_next_one() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        rig.result(token, Ok(true));
        rig.event(control_event(&mode("balance")));
        assert!(rig.rt.picks.is_none());
        rig.ev("session.deleted", json!({}));
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let fx = rig.created(detail("pi-draft-2", &[mode("economy")]));
        let (session, id, value, _) = run_of(&fx).unwrap();
        assert_eq!(
            (session.as_str(), id.as_str(), value),
            ("pi-draft-2", "mode", text("balance"))
        );
    }

    #[test]
    fn a_control_declared_after_the_draft_session_started_gets_the_value_chosen_before() {
        let mut rig = Rig::new();
        // Clicked on the folder's remembered controls, before the session reported.
        rig.pick(&mode("economy"), text("balance"));
        rig.ensure();
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let fx = rig.created(detail("pi-draft", &[]));
        // The session does not have the control yet: nothing to run it on.
        assert_eq!(runs(&fx), 0);
        let fx = rig.ev("extension.control", json!({ "control": mode("economy") }));
        let (session, id, value, _) = run_of(&fx).unwrap();
        assert_eq!(
            (session.as_str(), id.as_str(), value),
            ("pi-draft", "mode", text("balance"))
        );
    }

    #[test]
    fn a_click_that_failed_is_not_applied_to_a_session_created_without_the_draft_session() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        let fx = rig.result(token, Err(ControlError::Other));
        assert_eq!(fx, vec![Effect::Toast("Could not change Mode".into())]);
        assert!(rig.rt.picks.is_none());
        rig.rt.consume("draft-1", Some("/work"));
        // The composer showed economy again, so the new session keeps economy.
        let wanted = rig.rt.after_create("draft-1", "pi-new", Some("pi-draft"));
        assert_eq!(wanted, vec![("mode".to_owned(), text("economy"))]);
        assert!(!needs_apply(Some(&mode("economy")), &wanted[0].1));
    }

    #[test]
    fn a_model_turn_in_the_draft_session_hands_it_over() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        // A command running without a turn changes nothing.
        rig.ev(
            "session.lifecycle",
            json!({ "state": "busy", "command": "/balance" }),
        );
        assert_eq!(rig.entry().status, Status::Ready);
        assert_eq!(rig.entry().session_id.as_deref(), Some("pi-draft"));
        // The command sent a message: the daemon made the session an ordinary one.
        rig.ev("session.lifecycle", json!({ "state": "busy" }));
        rig.result(token, Ok(true));
        let e = rig.entry();
        assert_eq!(e.status, Status::Failed);
        assert!(e.session_id.is_none() && e.turn_started);
        assert!(rig.rt.picks.is_none());
        assert!(discards(&rig.log).is_empty());

        // Neither the window coming back nor a click starts another draft session.
        rig.log.clear();
        assert!(rig.ensure().is_empty());
        rig.now += Duration::from_secs(60);
        assert!(rig.ensure().is_empty());
        let fx = rig.pick(&mode("economy"), text("economy"));
        assert!(fx.is_empty());
        assert_eq!(rig.rt.retry_at(), None);
        // The send creates as usual; the click that started the turn is not run again, the
        // one made afterwards is.
        let (consumed, fx) = rig.rt.consume("draft-1", Some("/work"));
        assert!(consumed.is_none());
        assert!(fx.is_empty());
        let wanted = rig.rt.after_create("draft-1", "pi-new", None);
        assert_eq!(wanted, vec![("mode".to_owned(), text("economy"))]);
        assert!(needs_apply(Some(&mode("balance")), &wanted[0].1));
    }

    #[test]
    fn a_send_that_could_not_adopt_applies_every_chosen_value_the_new_session_lacks() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        rig.result(token, Ok(true));
        rig.event(control_event(&mode("balance")));
        let (consumed, _) = rig.rt.consume("draft-1", Some("/work"));
        // The daemon had dropped it: a new session with its own id.
        let wanted = rig.rt.after_create(
            "draft-1",
            "pi-new",
            consumed.as_ref().map(|c| c.session_id.as_str()),
        );
        assert_eq!(wanted, vec![("mode".to_owned(), text("balance"))]);

        // Adopted: what the draft session confirmed is not run again.
        rig.ensure_for("draft-2");
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        rig.created(detail("pi-draft", &[mode("economy")]));
        let fx = rig
            .rt
            .pick("draft-2", &mode("economy"), text("balance"), rig.now);
        let (_, _, _, token) = run_of(&fx).unwrap();
        rig.result(token, Ok(true));
        rig.event(control_event(&mode("balance")));
        let (adopted, _) = rig.rt.consume("draft-2", Some("/work"));
        let wanted = rig.rt.after_create(
            "draft-2",
            "pi-draft",
            adopted.as_ref().map(|c| c.session_id.as_str()),
        );
        assert!(wanted.is_empty());
    }

    #[test]
    fn an_adopting_send_still_runs_a_click_that_never_reached_the_draft_session() {
        let mut rig = Rig::new();
        rig.start();
        // Out, unconfirmed: it ran there. A second one waits behind it.
        let first = rig.pick(&mode("economy"), text("balance"));
        assert_eq!(runs(&first), 1);
        rig.pick(&plan(false), ControlValue::Bool(true));
        let wanted = rig.rt.after_create("draft-1", "pi-draft", Some("pi-draft"));
        assert_eq!(wanted, vec![("plan".to_owned(), ControlValue::Bool(true))]);
    }

    #[test]
    fn a_click_that_did_not_run_while_the_runtime_shows_another_value_restarts_a_dropped_session() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        // Not run, yet the runtime shows economy: the draft session is gone.
        let fx = rig.result(token, Ok(false));
        assert_eq!(
            fx,
            vec![
                Effect::Discard {
                    session: "pi-draft".into(),
                    directory: "/work".into()
                },
                Effect::Health {
                    generation: rig.gen_()
                },
            ]
        );
        assert_eq!(rig.entry().status, Status::Starting);
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let fx = rig.created(detail("pi-draft-2", &[mode("economy")]));
        let (session, _, value, _) = run_of(&fx).unwrap();
        assert_eq!((session.as_str(), value), ("pi-draft-2", text("balance")));
        assert_eq!(discards(&rig.log), vec!["pi-draft".to_owned()]);
    }

    #[test]
    fn a_control_run_the_daemon_called_gone_restarts_the_session() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        let fx = rig.result(token, Err(ControlError::Gone));
        assert_eq!(discards(&fx), vec!["pi-draft".to_owned()]);
        assert_eq!(rig.entry().status, Status::Starting);
        // The click is unsent again and waits for the new session.
        assert!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .unwrap()
                .sent_at
                .is_none()
        );
    }

    #[test]
    fn a_push_the_daemon_answers_with_an_unknown_session_restarts_then_backs_off() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m2");
        let fx = rig.advance(350);
        let Some(Effect::SetModel { echo_token, .. }) = fx.first().cloned() else {
            panic!("expected a model push, got {fx:?}");
        };
        let fx = rig
            .rt
            .on_push_failed(PushKind::Model, echo_token, "pi-draft", true, rig.now);
        let fx = rig.take(fx);
        assert_eq!(discards(&fx), vec!["pi-draft".to_owned()]);
        rig.health(Ok(health(&[DRAFT_CAPABILITY])));
        let fx = rig.created(detail("pi-draft-2", &[mode("economy")]));
        assert_eq!(rig.entry().session_id.as_deref(), Some("pi-draft-2"));
        // The new session gets the composer's model again.
        let Some(Effect::SetModel { echo_token, .. }) = fx
            .iter()
            .find(|e| matches!(e, Effect::SetModel { .. }))
            .cloned()
        else {
            panic!("expected the push to repeat");
        };

        // One that keeps dropping them backs off instead of looping.
        let fx = rig
            .rt
            .on_push_failed(PushKind::Model, echo_token, "pi-draft-2", true, rig.now);
        assert_eq!(discards(&fx), vec!["pi-draft-2".to_owned()]);
        assert_eq!(fx.len(), 1);
        let e = rig.entry();
        assert_eq!(e.status, Status::Failed);
        assert!(e.session_id.is_none());
        assert_eq!(e.failed_at, Some(rig.now));
    }

    #[test]
    fn a_failed_push_frees_its_echo_slot() {
        let mut rig = Rig::new();
        rig.start();
        rig.set_model("m2");
        let fx = rig.advance(350);
        let Some(Effect::SetModel { echo_token, .. }) = fx.first().cloned() else {
            panic!("expected a model push");
        };
        rig.rt
            .on_push_failed(PushKind::Model, echo_token, "pi-draft", false, rig.now);
        rig.set_model("m1");
        // Not an echo any more: the runtime's own change to m2 is adopted.
        let fx = rig.ev(
            "session.model",
            json!({ "model": { "providerId": "p", "modelId": "m2" } }),
        );
        assert_eq!(fx[0], Effect::SetComposerModel(model_ref("m2")));
    }

    #[test]
    fn clicks_run_one_at_a_time() {
        let mut rig = Rig::new();
        rig.start_with("pi-draft", &[mode("economy"), plan(false)]);
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, first_id, _, token) = run_of(&fx).unwrap();
        assert_eq!(first_id, "mode");
        let fx = rig.pick(&plan(false), ControlValue::Bool(true));
        assert_eq!(runs(&fx), 0);
        let fx = rig.result(token, Ok(true));
        let (_, second_id, value, _) = run_of(&fx).unwrap();
        assert_eq!(
            (second_id.as_str(), value),
            ("plan", ControlValue::Bool(true))
        );
    }

    #[test]
    fn a_stale_result_is_ignored() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        assert!(rig.result(token + 100, Ok(true)).is_empty());
        assert!(rig.rt.in_flight.is_some());
    }

    #[test]
    fn a_sent_click_is_shown_8_seconds_at_most_then_the_draft_goes_back_to_the_sessions_value() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        rig.result(token, Ok(true));
        assert_eq!(rig.rt.next_deadline(), Some(rig.now + PICK_PENDING));
        rig.advance(7_999);
        assert!(rig.rt.picks.is_some());
        rig.advance(1);
        assert!(rig.rt.picks.is_none());
        // Unchosen: the draft has the session's value (economy) again.
        assert_eq!(
            rig.rt.chosen_for("draft-1").get("mode"),
            Some(&text("economy"))
        );
        assert_eq!(rig.rt.next_deadline(), None);
    }

    #[test]
    fn an_older_clicks_timer_does_not_clear_a_newer_click_on_the_same_control() {
        let mut rig = Rig::new();
        rig.start();
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, first) = run_of(&fx).unwrap();
        rig.result(first, Ok(true));
        rig.event(control_event(&mode("balance")));
        let fx = rig.pick(&mode("balance"), text("economy"));
        let (_, _, _, second) = run_of(&fx).unwrap();
        assert_ne!(first, second);
        // The older click's timer, should it still fire, finds a newer click and leaves it.
        rig.rt.timers.push(PickTimer {
            token: first,
            at: rig.now + Duration::from_secs(1),
            draft_id: "draft-1".into(),
            id: "mode".into(),
        });
        rig.advance(1_000);
        assert_eq!(
            rig.rt
                .picks_for("draft-1")
                .get("mode")
                .map(|p| p.value.clone()),
            Some(text("economy"))
        );
        rig.advance(8_000);
        assert!(rig.rt.picks.is_none());
    }

    #[test]
    fn a_send_waits_briefly_for_a_click_still_running_on_the_draft_session() {
        let mut rig = Rig::new();
        rig.start();
        assert!(!rig.rt.settling("draft-1"));
        let fx = rig.pick(&mode("economy"), text("balance"));
        let (_, _, _, token) = run_of(&fx).unwrap();
        assert!(rig.rt.settling("draft-1"));
        rig.result(token, Ok(true));
        // Answered, but the extension has not reported it yet.
        assert!(rig.rt.settling("draft-1"));
        rig.event(control_event(&mode("balance")));
        assert!(!rig.rt.settling("draft-1"));
        assert!(!rig.rt.settling("draft-other"));
    }

    #[test]
    fn a_draft_that_is_not_open_forgets_its_clicks_and_a_moved_draft_is_released() {
        let mut rig = Rig::new();
        rig.start();
        rig.pick(&mode("economy"), text("balance"));
        rig.rt.forget_picks_unless(Some("draft-1"));
        assert!(rig.rt.picks.is_some());
        rig.rt.forget_picks_unless(Some("draft-2"));
        assert!(rig.rt.picks.is_none());

        assert!(!rig.rt.should_release(Some(&target())));
        assert!(rig.rt.should_release(None));
        assert!(rig.rt.should_release(Some(&Target {
            draft_id: "draft-1".into(),
            directory: "/other".into()
        })));
    }

    #[test]
    fn accessors_report_the_drafts_own_entry_only() {
        let mut rig = Rig::new();
        assert!(rig.rt.controls_for("draft-1", "/work").is_none());
        rig.start();
        assert_eq!(
            rig.rt.controls_for("draft-1", "/work"),
            Some([mode("economy")].as_slice())
        );
        assert!(rig.rt.controls_for("draft-1", "/other").is_none());
        assert!(rig.rt.controls_for("draft-2", "/work").is_none());
        assert_eq!(rig.rt.status_for("draft-1", "/work"), Some(Status::Ready));
        assert!(rig.rt.is_ready_for("draft-1"));
        assert!(!rig.rt.is_ready_for("draft-2"));
    }

    #[test]
    fn a_snapshot_replaces_the_controls_and_one_without_the_list_changes_nothing() {
        let mut rig = Rig::new();
        rig.start();
        let snapshot = |extra: Value| {
            let mut base = json!({
                "snapshot": {
                    "sessionId": "pi-draft", "directory": "/work", "lastSequence": 9,
                    "isStreaming": false, "lifecycle": "idle"
                }
            });
            base["snapshot"]
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            base
        };
        let fx = rig.ev("session.snapshot", snapshot(json!({})));
        assert!(fx.is_empty());
        assert_eq!(rig.entry().controls, Some(vec![mode("economy")]));
        let fx = rig.ev(
            "session.snapshot",
            snapshot(json!({ "extensionControls": [mode("balance")] })),
        );
        assert_eq!(rig.entry().controls, Some(vec![mode("balance")]));
        assert!(matches!(fx.first(), Some(Effect::Remember { .. })));
    }

    #[test]
    fn ordered_map_keeps_insertion_order_and_replaces_in_place() {
        let mut map = OrderedMap::new();
        map.insert("b".to_owned(), 1);
        map.insert("a".to_owned(), 2);
        map.insert("b".to_owned(), 3);
        let keys: Vec<_> = map.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(keys, vec![("b", 3), ("a", 2)]);
        assert_eq!(map.remove("b"), Some(3));
        assert_eq!(map.len(), 1);
    }

    // ---- remembered controls

    #[test]
    fn remembers_a_folders_controls_per_folder() {
        let mut r = Remembered::new();
        assert!(r.remember("/repo", &[mode("balance"), plan(true)], true, 1));
        assert_eq!(r.read("/repo"), &[mode("balance"), plan(true)]);
        assert!(r.read("/other").is_empty());
        assert!(r.read("").is_empty());
        // Unchanged: nothing to persist.
        assert!(!r.remember("/repo", &[mode("balance"), plan(true)], true, 2));
        assert!(!r.remember("", &[plan(true)], true, 3));
    }

    #[test]
    fn a_drafts_empty_set_replaces_the_picture_an_open_sessions_does_not() {
        let mut r = Remembered::new();
        r.remember("/repo", &[plan(true)], true, 1);
        assert!(!r.remember("/repo", &[], false, 2));
        assert_eq!(r.read("/repo"), &[plan(true)]);
        assert!(r.remember("/repo", &[], true, 3));
        assert!(r.read("/repo").is_empty());
    }

    #[test]
    fn drops_malformed_stored_controls_and_unreadable_storage() {
        let stored = json!({
            "/repo": {
                "controls": [
                    plan(true),
                    { "id": "bad", "kind": "cycle", "label": "Bad", "options": [] },
                    "nonsense"
                ],
                "at": 1
            },
            "/no-at": { "controls": [plan(true)] },
            "/no-controls": { "at": 1 },
            "/junk": 7
        });
        let r = Remembered::from_json(&stored);
        assert_eq!(r.read("/repo"), &[plan(true)]);
        assert!(
            r.read("/no-at").is_empty()
                && r.read("/no-controls").is_empty()
                && r.read("/junk").is_empty()
        );
        assert_eq!(
            Remembered::from_json(&json!("{not json")),
            Remembered::new()
        );
        assert_eq!(Remembered::from_json(&json!([1, 2])), Remembered::new());
    }

    #[test]
    fn keeps_the_most_recently_seen_folders_only() {
        let mut r = Remembered::new();
        for index in 0..45u64 {
            r.remember(&format!("/repo-{index}"), &[plan(true)], true, index + 1);
        }
        assert_eq!(r.to_json().as_object().unwrap().len(), 40);
        assert!(r.read("/repo-0").is_empty());
        assert!(r.read("/repo-4").is_empty());
        assert_eq!(r.read("/repo-5"), &[plan(true)]);
        assert_eq!(r.read("/repo-44"), &[plan(true)]);
        // Reading a persisted oversized map trims the same way.
        let mut big = serde_json::Map::new();
        for index in 0..45u64 {
            big.insert(
                format!("/repo-{index}"),
                json!({ "controls": [plan(true)], "at": index + 1 }),
            );
        }
        let r = Remembered::from_json(&Value::Object(big));
        assert_eq!(r.to_json().as_object().unwrap().len(), 40);
        assert!(r.read("/repo-0").is_empty());
    }

    #[test]
    fn caps_the_controls_per_folder() {
        let many: Vec<ComposerControl> = (0..20)
            .map(|i| ComposerControl {
                id: format!("c{i}"),
                ..plan(true)
            })
            .collect();
        let mut r = Remembered::new();
        r.remember("/repo", &many, true, 1);
        assert_eq!(r.read("/repo").len(), 16);
    }

    #[test]
    fn round_trips_through_json() {
        let mut r = Remembered::new();
        r.remember("/repo", &[mode("balance"), plan(true), action()], true, 5);
        assert_eq!(Remembered::from_json(&r.to_json()), r);
    }

    #[test]
    fn validates_the_shape_the_composer_draws() {
        assert!(is_remembered_control(&mode("balance")));
        assert!(is_remembered_control(&action()));
        let no_command = ComposerControl {
            kind: ComposerControlKind::Action {
                command: String::new(),
            },
            ..action()
        };
        assert!(!is_remembered_control(&no_command));
        assert!(!is_remembered_control(&ComposerControl {
            id: "x".repeat(65),
            ..plan(true)
        }));
        assert!(!is_remembered_control(&ComposerControl {
            label: String::new(),
            ..plan(true)
        }));
        assert!(!is_remembered_control(&ComposerControl {
            description: Some("d".repeat(401)),
            ..plan(true)
        }));
        assert!(!is_remembered_control(&ComposerControl {
            icon: Some("i".repeat(65)),
            ..plan(true)
        }));
        // A cycle needs 2 to 12 options.
        let one_option = ComposerControl {
            kind: ComposerControlKind::Cycle {
                options: vec![ComposerControlOption {
                    value: "a".into(),
                    label: "A".into(),
                    command: "a".into(),
                }],
                value: None,
            },
            ..mode("a")
        };
        assert!(!is_remembered_control(&one_option));
        assert!(!is_remembered_control(&ComposerControl {
            kind: ComposerControlKind::Unknown,
            ..plan(true)
        }));
    }

    #[test]
    fn validates_menus() {
        let menu = |items: Value| -> ComposerControl {
            serde_json::from_value(
                json!({ "id": "m", "kind": "menu", "label": "Menu", "items": items }),
            )
            .unwrap()
        };
        let item = json!({ "id": "a", "label": "A", "command": "a" });
        assert!(is_remembered_control(&menu(
            json!([item, { "separator": true }, item])
        )));
        assert!(!is_remembered_control(&menu(json!([]))));
        assert!(!is_remembered_control(&menu(Value::Array(vec![
            item.clone(
            );
            24
        ]))));
        assert!(is_remembered_control(&menu(Value::Array(vec![
            item.clone();
            23
        ]))));
        assert!(!is_remembered_control(&menu(
            json!([{ "id": "a", "label": "A", "command": "" }])
        )));
        assert!(!is_remembered_control(&menu(
            json!([{ "separator": false }])
        )));
    }
}
