#![allow(dead_code)] // UI wiring is pending: nothing in the app calls the queue yet.
//! The client-side follow-up queue. Port of `stores/messageQueueStore.ts`, of
//! the dispatch rules in `hooks/useQueuedMessageAutoSend.ts`, and of the
//! state the queued-message chips read (`components/chat/QueuedMessageChips`).
//!
//! When the user sends while a session is busy and the follow-up behaviour is
//! `queue`, the message is held here and drained as a `followUp` once the
//! session is authoritatively idle. Pure logic: no UI, no IO, no clock (the
//! caller passes `now_ms`), no network. The caller performs the send and
//! reports how it ended.
//!
//! Invariants carried over from React:
//!
//! - Capacity is 20 messages per target and 50 targets overall. A full queue
//!   refuses before any mutation; nothing in flight or uncertain is evicted.
//! - A dispatch first **claims** the entry (transient, never persisted) and
//!   records a persisted [`DeliveryAttempt`] (kind + stable operation id =
//!   the queue id + stream epoch) before the send can deliver. A reload with
//!   an attempt present holds instead of resending.
//! - Outcomes: accepted removes the entry; a definite rejection clears the
//!   attempt and sets `send_failed` (no retry loop; later entries still
//!   send; an explicit steer may retry it); an unconfirmed send keeps the
//!   attempt and is never auto-resent (recovery is a receipt check); a send
//!   the server refused before anything ran (session switching daemons)
//!   drops the attempt and is retried on bounded backoff.
//! - An earlier claimed or uncertain entry holds the whole queue (FIFO).
//! - Only a live, hydrated, non-archived idle row dispatches. A cold row asks
//!   for one hydration at a time on bounded backoff; cached idle is never
//!   authority.
//! - The send configuration (model, agent, variant) is captured at queue time
//!   and used as-is; it is never re-resolved from mutable state at send time.
//!
//! Persistence is hand-written over `serde_json::Value` (`pc-app` has no
//! `serde` dependency). Claims and the auto-send bookkeeping are transient.

use std::collections::{BTreeMap, BTreeSet};

use pc_protocol::{ErrorCode, SendKind};
use pc_sync::{FollowUpBehavior, Lifecycle, SendOutcome, SendRefused};
use serde_json::{Map, Value, json};

pub const MAX_MESSAGES_PER_QUEUE: usize = 20;
pub const MAX_QUEUE_TARGETS: usize = 50;
/// `RECENT_ABORT_WINDOW_MS`: dispatch holds this long after an abort.
pub const RECENT_ABORT_WINDOW_MS: f64 = 2000.0;
const RETRY_BASE_DELAY_MS: f64 = 2000.0;
const RETRY_MAX_DELAY_MS: f64 = 60_000.0;
/// Persisted shape version (`persist.version`). Below 2, queues were keyed by
/// session id only and are quarantined instead of activated.
pub const PERSIST_VERSION: u64 = 2;
/// Chip text is the first line cut to this many characters.
const CHIP_LINE_MAX: usize = 100;

pub const NOTICE_UNCERTAIN: &str = "Follow-up status uncertain. Check status before retrying.";
pub const NOTICE_FAILED: &str = "Follow-up message failed to send. Use Send now to retry.";
pub const NOTICE_LIMIT: &str =
    "Follow-up limit reached. Remove a pending message before adding another.";

// -- follow-up behaviour -------------------------------------------------------

/// `normalizeFollowUpBehavior`: `immediate` (removed) collapses onto `steer`;
/// unknown values fall back to the legacy `queueModeEnabled` flag, then to
/// the default (`queue`).
pub fn normalize_follow_up_behavior(
    value: Option<&str>,
    legacy_queue_mode_enabled: Option<bool>,
) -> FollowUpBehavior {
    match value {
        Some("immediate" | "steer") => return FollowUpBehavior::Steer,
        Some("queue") => return FollowUpBehavior::Queue,
        _ => {}
    }
    match legacy_queue_mode_enabled {
        Some(false) => FollowUpBehavior::Steer,
        Some(true) => FollowUpBehavior::Queue,
        None => FollowUpBehavior::default(),
    }
}

fn behavior_str(behavior: FollowUpBehavior) -> &'static str {
    match behavior {
        FollowUpBehavior::Steer => "steer",
        FollowUpBehavior::Queue => "queue",
    }
}

// -- target --------------------------------------------------------------------

/// Runtime + directory + session. Runtime keys keep colliding session ids on
/// different servers apart; the directory keeps a colliding id in another
/// directory from receiving a send.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QueueTarget {
    pub runtime_key: String,
    pub directory: String,
    pub session_id: String,
}

/// `normalizePath`: trimmed, `/` separators, upper-case drive letter, no
/// trailing slash. `None` for empty input.
pub fn normalize_directory(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut replaced = trimmed.replace('\\', "/");
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_lowercase() && bytes[1] == b':' {
        let upper = replaced[..1].to_ascii_uppercase();
        replaced.replace_range(..1, &upper);
    }
    if replaced == "/" {
        return Some(replaced);
    }
    let stripped = if replaced.len() > 1 {
        replaced.trim_end_matches('/')
    } else {
        replaced.as_str()
    };
    (!stripped.is_empty()).then(|| stripped.to_string())
}

impl QueueTarget {
    /// `createMessageQueueTarget`. `None` when any part is empty.
    pub fn new(session_id: &str, directory: &str, runtime_key: &str) -> Option<Self> {
        let directory = normalize_directory(directory)?;
        if runtime_key.is_empty() || session_id.is_empty() {
            return None;
        }
        Some(Self {
            runtime_key: runtime_key.to_string(),
            directory,
            session_id: session_id.to_string(),
        })
    }

    /// `getMessageQueueKey`.
    pub fn key(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.runtime_key, self.directory, self.session_id
        )
    }

    /// `parseMessageQueueKey`.
    pub fn parse_key(key: &str) -> Option<Self> {
        let mut parts = key.splitn(3, '\n');
        let runtime = parts.next()?;
        let directory = parts.next()?;
        let session = parts.next()?;
        Self::new(session, directory, runtime)
    }
}

// -- entries -------------------------------------------------------------------

/// Send configuration captured at queue time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendConfig {
    pub provider_id: String,
    pub model_id: String,
    pub agent: Option<String>,
    pub variant: Option<String>,
}

/// Persisted uncertain-delivery marker. The receipt key includes `kind`, so a
/// retry across kinds cannot dedupe: recovery is a receipt check, never a
/// cross-kind resend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryAttempt {
    pub kind: SendKind,
    /// The queue id, used as the send's operation id.
    pub operation_id: String,
    /// Daemon lifetime captured before dispatch. `None` only for an attempt
    /// recorded without an observed epoch.
    pub stream_epoch: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueuedMessage {
    pub id: String,
    pub content: String,
    /// Opaque server-side attachment ids (the lead connects these to
    /// `composer_data::attachments`). Removing an ordinary entry returns them
    /// so the caller can delete the uploads; an entry with a delivery attempt
    /// never releases them (the daemon may already hold the bytes).
    pub attachments: Vec<String>,
    pub created_at_ms: f64,
    pub send_config: Option<SendConfig>,
    pub delivery_attempt: Option<DeliveryAttempt>,
    /// Confirmed rejection. A fixed flag, never a raw error string.
    pub send_failed: bool,
}

/// What `add` takes (`Omit<QueuedMessage, 'id' | 'createdAt' | ...>`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewQueuedMessage {
    pub content: String,
    pub attachments: Vec<String>,
    pub send_config: Option<SendConfig>,
}

/// Why `add` refused. Nothing was mutated; keep the composer draft and show
/// [`NOTICE_LIMIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueFull {
    Target,
    Global,
}

/// The current runtime and the stream epoch observed for the session being
/// acted on. Claims and attempts are refused for another runtime or without
/// an epoch.
#[derive(Debug, Clone, Copy)]
pub struct SendContext<'a> {
    pub runtime_key: &'a str,
    pub stream_epoch: Option<&'a str>,
}

// -- auto-send types -----------------------------------------------------------

/// What the live store says about the target session. `Unavailable` covers a
/// disconnected runtime, a missing row, a directory that does not own the id,
/// and an archived row: nothing can be decided and hydration cannot help.
#[derive(Debug, Clone, Copy)]
pub enum SessionGate<'a> {
    Unavailable,
    Row {
        lifecycle: &'a Lifecycle,
        hydrated: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// Live evidence of a terminal lifecycle on a hydrated row.
    Ready,
    Busy,
    /// No decision possible. `demand` means a hydration could resolve it.
    Unknown {
        demand: bool,
    },
}

/// `resolveQueuedAutoSendReadiness`, over what the caller already resolved.
pub fn resolve_readiness(gate: &SessionGate<'_>) -> Readiness {
    match gate {
        SessionGate::Unavailable => Readiness::Unknown { demand: false },
        SessionGate::Row { lifecycle, .. } if lifecycle.is_active() => Readiness::Busy,
        SessionGate::Row {
            hydrated: false, ..
        } => Readiness::Unknown { demand: true },
        SessionGate::Row { .. } => Readiness::Ready,
    }
}

pub struct AutoSendInput<'a> {
    pub ctx: SendContext<'a>,
    pub gate: SessionGate<'a>,
    pub now_ms: f64,
    /// [`abort_hold_until`] for the session, if it was aborted recently.
    pub abort_hold_until_ms: Option<f64>,
    /// Current configuration, used only for legacy entries queued before
    /// `send_config` was captured.
    pub fallback_config: Option<&'a SendConfig>,
}

/// `getAbortHoldUntil`: the time the abort window closes, if still open.
pub fn abort_hold_until(abort_at_ms: f64, now_ms: f64) -> Option<f64> {
    let until = abort_at_ms + RECENT_ABORT_WINDOW_MS;
    (now_ms < until).then_some(until)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    EmptyQueue,
    /// The target belongs to another runtime than the current one.
    StaleRuntime,
    /// A send or hydration for this target is already outstanding.
    InFlight,
    Busy,
    /// Nothing can be decided and no hydration can help.
    Unavailable,
    /// Every entry is failed, or an earlier one is claimed/uncertain (FIFO), or
    /// no stream epoch is observed.
    NoCandidate,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AutoSend {
    /// Nothing to dispatch now; the next lifecycle/connection/queue change
    /// re-runs the scan.
    Hold(Hold),
    /// Hold, and re-run the scan at this time (ms).
    WakeAt(f64),
    /// Row is cold: hydrate the session, then call
    /// [`MessageQueue::hydration_settled`]. The target is marked in flight.
    DemandHydration,
    /// Send this now. The entry is claimed and its attempt recorded.
    Dispatch(Box<Dispatch>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Auto,
    SendNow,
}

/// One claimed send. Build the `SendRequest` from it with
/// `operation_id` as the operation id, `kind` as the kind, and `content`
/// (plus `attachments`) as the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Dispatch {
    pub target: QueueTarget,
    pub origin: Origin,
    /// The queue id; also the send's operation id.
    pub operation_id: String,
    pub kind: SendKind,
    pub content: String,
    pub attachments: Vec<String>,
    /// Captured at queue time (auto-send: already resolved against the
    /// fallback). Send-now with a legacy entry may have `None`.
    pub config: Option<SendConfig>,
    pub stream_epoch: String,
}

/// How a queued send ended, as the queue sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuedSendResult {
    Accepted,
    /// Definite 4xx rejection: the send never ran.
    Rejected,
    /// Transport failure, 5xx, timeout, stale epoch: may have been delivered.
    Unconfirmed,
    /// `SESSION_IN_USE` with reason `SESSION_SWITCHING`: refused before
    /// anything ran, will work later unchanged. `SendOutcome` loses the
    /// reason, so the caller derives this from the client error in `live.rs`.
    RefusedSwitching,
    /// The local store refused to start it (`SendRefused`): nothing was sent.
    NotSent,
    /// The session was deleted: its queue is undeliverable.
    SessionDeleted,
}

impl From<&SendOutcome> for QueuedSendResult {
    /// Never yields `RefusedSwitching`; see its note.
    fn from(outcome: &SendOutcome) -> Self {
        match outcome {
            SendOutcome::Accepted(_) => Self::Accepted,
            SendOutcome::Rejected { code, .. } => match code {
                Some(ErrorCode::InvalidSession) => Self::SessionDeleted,
                _ => Self::Rejected,
            },
            SendOutcome::Unconfirmed { .. } => Self::Unconfirmed,
        }
    }
}

impl From<&SendRefused> for QueuedSendResult {
    fn from(refused: &SendRefused) -> Self {
        match refused {
            SendRefused::Deleted => Self::SessionDeleted,
            SendRefused::NotResident | SendRefused::NoEpoch | SendRefused::DuplicateOperation => {
                Self::NotSent
            }
        }
    }
}

/// Toast text the UI should show after a send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// [`NOTICE_UNCERTAIN`].
    Uncertain,
    /// [`NOTICE_FAILED`].
    Failed,
}

impl Notice {
    pub fn text(self) -> &'static str {
        match self {
            Self::Uncertain => NOTICE_UNCERTAIN,
            Self::Failed => NOTICE_FAILED,
        }
    }

    /// React dedupes toasts with this id.
    pub fn dedupe_id(self, target: &QueueTarget, message_id: &str) -> String {
        let tag = match self {
            Self::Uncertain => "follow-up-unconfirmed",
            Self::Failed => "follow-up-failed",
        };
        format!("{tag}:{}:{message_id}", target.key())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SendFinished {
    pub notice: Option<Notice>,
    /// Re-run the scan at this time (backoff after a refused send).
    pub wake_at_ms: Option<f64>,
    /// Uploads the caller may delete (deleted session only).
    pub orphaned_attachments: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HydrationOutcome {
    /// The row is now hydrated.
    Hydrated,
    /// The row is gone (deleted): no backoff, the queue was undeliverable.
    RowGone,
    /// Still cold; schedule bounded backoff.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendNowRefused {
    /// Already sending, uncertain, or no such entry. Do nothing.
    NotClaimable,
    /// No epoch to bind the steer to: the entry is held as uncertain.
    NoEpoch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptStatus {
    Accepted,
    Pending,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptNotice {
    /// Accepted: the chip was removed.
    Completed,
    /// "Delivery still pending. Follow-ups are on hold. Check again later."
    Pending,
    /// "Delivery status unknown. The message stays on hold. No resend attempted."
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct AutoSendFailure {
    failures: u32,
    next_attempt_at_ms: f64,
}

/// `getQueuedAutoSendRetryDelayMs`: 2 s doubling, capped at 60 s.
pub fn retry_delay_ms(failures: u32) -> f64 {
    let exponent = failures.saturating_sub(1).min(16);
    (RETRY_BASE_DELAY_MS * f64::from(1u32 << exponent)).min(RETRY_MAX_DELAY_MS)
}

// -- chips view ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipState {
    Normal,
    Sending,
    Checking,
    Failed,
    Uncertain,
}

impl ChipState {
    /// The line under the chip, if any.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Normal => None,
            Self::Sending => Some("Sending…"),
            Self::Checking => Some("Checking status…"),
            Self::Failed => Some("Send failed. Retry with Steer or remove."),
            Self::Uncertain => Some("Delivery uncertain. Check status before retrying."),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChipView {
    pub id: String,
    /// First line, cut at 100 characters, `...` when cut or multi-line.
    pub first_line: String,
    pub attachment_count: usize,
    pub state: ChipState,
    /// Edit and Remove are disabled while sending or checking.
    pub can_edit: bool,
    pub can_remove: bool,
    /// "Steer" (send now): only without an attempt, and not while an
    /// extension command runs.
    pub can_send_now: bool,
    /// "Check status": only with an attempt.
    pub can_check: bool,
}

fn chip_first_line(content: &str) -> String {
    let mut lines = content.split('\n');
    let first = lines.next().unwrap_or("");
    let multiline = lines.next().is_some();
    if first.chars().count() > CHIP_LINE_MAX {
        let cut: String = first.chars().take(CHIP_LINE_MAX).collect();
        return format!("{cut}...");
    }
    if multiline {
        format!("{first}...")
    } else {
        first.to_string()
    }
}

// -- persistence ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistError {
    /// Not a JSON object with a numeric `version`. Malformed data is a failure,
    /// not an empty queue.
    Malformed,
    /// Written by a newer build.
    NewerVersion(u64),
}

pub struct Loaded {
    pub queue: MessageQueue,
    /// Message objects that could not be parsed and were left out. One bad
    /// entry never erases the rest.
    pub dropped_entries: usize,
}

// -- the queue -----------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct MessageQueue {
    queues: BTreeMap<QueueTarget, Vec<QueuedMessage>>,
    /// Pre-v2 session-keyed queues: kept, never activated.
    quarantined_legacy: BTreeMap<String, Vec<QueuedMessage>>,
    follow_up_behavior: FollowUpBehavior,
    /// Transient claims (`sendingIds`). Never persisted.
    sending: BTreeMap<QueueTarget, Vec<String>>,
    /// One outstanding send or hydration demand per target.
    in_flight: BTreeSet<QueueTarget>,
    send_failures: BTreeMap<QueueTarget, (String, AutoSendFailure)>,
    hydrate_failures: BTreeMap<QueueTarget, AutoSendFailure>,
}

fn new_queue_id() -> String {
    format!("queued-{}", uuid::Uuid::new_v4())
}

/// `Date.now()`: whole milliseconds, so a persisted time reads back exactly.
fn now_wall_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// Attachments an explicit removal may delete: only entries without a
/// delivery attempt.
fn ordinary_attachments<'a>(messages: impl IntoIterator<Item = &'a QueuedMessage>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for message in messages {
        if message.delivery_attempt.is_some() {
            continue;
        }
        for id in &message.attachments {
            if seen.insert(id.clone()) {
                out.push(id.clone());
            }
        }
    }
    out
}

impl MessageQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn follow_up_behavior(&self) -> FollowUpBehavior {
        self.follow_up_behavior
    }

    pub fn set_follow_up_behavior(&mut self, behavior: FollowUpBehavior) {
        self.follow_up_behavior = behavior;
    }

    /// `getQueueForTarget`.
    pub fn queue_for(&self, target: &QueueTarget) -> &[QueuedMessage] {
        self.queues.get(target).map_or(&[], Vec::as_slice)
    }

    /// Targets that hold at least one entry (the scan set).
    pub fn targets(&self) -> impl Iterator<Item = &QueueTarget> {
        self.queues.keys()
    }

    /// Targets the auto-send scan serves: the current runtime and the focused
    /// directory only. Other directories wait for their own focus.
    pub fn scan_targets(&self, runtime_key: &str, directory: &str) -> Vec<QueueTarget> {
        let directory = normalize_directory(directory);
        self.queues
            .iter()
            .filter(|(target, queue)| {
                !queue.is_empty()
                    && target.runtime_key == runtime_key
                    && Some(&target.directory) == directory.as_ref()
            })
            .map(|(target, _)| target.clone())
            .collect()
    }

    pub fn quarantined_legacy(&self) -> &BTreeMap<String, Vec<QueuedMessage>> {
        &self.quarantined_legacy
    }

    pub fn is_sending(&self, target: &QueueTarget, id: &str) -> bool {
        self.sending
            .get(target)
            .is_some_and(|ids| ids.iter().any(|i| i == id))
    }

    pub fn sending_ids(&self, target: &QueueTarget) -> &[String] {
        self.sending.get(target).map_or(&[], Vec::as_slice)
    }

    /// `getSendableQueue`: the queue without claimed entries.
    pub fn sendable_queue(&self, target: &QueueTarget) -> Vec<&QueuedMessage> {
        self.queue_for(target)
            .iter()
            .filter(|m| !self.is_sending(target, &m.id))
            .collect()
    }

    fn prune(&mut self, target: &QueueTarget) {
        if self.queues.get(target).is_some_and(Vec::is_empty) {
            self.queues.remove(target);
        }
    }

    fn entry_mut(&mut self, target: &QueueTarget, id: &str) -> Option<&mut QueuedMessage> {
        self.queues.get_mut(target)?.iter_mut().find(|m| m.id == id)
    }

    // -- queue edits -----------------------------------------------------------

    /// `addToQueue`: bounded enqueue. Returns the new id, or why it refused.
    pub fn add(
        &mut self,
        target: &QueueTarget,
        message: NewQueuedMessage,
    ) -> Result<String, QueueFull> {
        let len = self.queues.get(target).map_or(0, Vec::len);
        if len >= MAX_MESSAGES_PER_QUEUE {
            return Err(QueueFull::Target);
        }
        if !self.queues.contains_key(target) && self.queues.len() >= MAX_QUEUE_TARGETS {
            return Err(QueueFull::Global);
        }
        let id = new_queue_id();
        self.queues
            .entry(target.clone())
            .or_default()
            .push(QueuedMessage {
                id: id.clone(),
                content: message.content,
                attachments: message.attachments,
                created_at_ms: now_wall_ms(),
                send_config: message.send_config,
                delivery_attempt: None,
                send_failed: false,
            });
        Ok(id)
    }

    /// `removeFromQueue`: refuses a claimed id. Returns uploads the caller may
    /// delete (none when the entry carried a delivery attempt).
    pub fn remove(&mut self, target: &QueueTarget, id: &str) -> Vec<String> {
        if self.is_sending(target, id) {
            return Vec::new();
        }
        let Some(queue) = self.queues.get_mut(target) else {
            return Vec::new();
        };
        let Some(index) = queue.iter().position(|m| m.id == id) else {
            return Vec::new();
        };
        let removed = queue.remove(index);
        self.prune(target);
        ordinary_attachments([&removed])
    }

    /// `reorderQueue`: moves `from` to where `to` is (drag and drop).
    pub fn reorder(&mut self, target: &QueueTarget, from_id: &str, to_id: &str) {
        if from_id == to_id {
            return;
        }
        let Some(queue) = self.queues.get_mut(target) else {
            return;
        };
        let (Some(from), Some(to)) = (
            queue.iter().position(|m| m.id == from_id),
            queue.iter().position(|m| m.id == to_id),
        ) else {
            return;
        };
        let moved = queue.remove(from);
        queue.insert(to, moved);
    }

    /// `popToInput` (Edit): take the entry back into the composer. Refuses a
    /// claimed id. The caller restores `content` and `attachments`.
    pub fn pop_to_input(&mut self, target: &QueueTarget, id: &str) -> Option<QueuedMessage> {
        if self.is_sending(target, id) {
            return None;
        }
        let queue = self.queues.get_mut(target)?;
        let index = queue.iter().position(|m| m.id == id)?;
        let message = queue.remove(index);
        self.prune(target);
        Some(message)
    }

    /// `clearQueue`: drops ordinary entries; claimed and uncertain ones stay.
    /// Returns uploads the caller may delete.
    pub fn clear_queue(&mut self, target: &QueueTarget) -> Vec<String> {
        let sending = self.sending.get(target).cloned().unwrap_or_default();
        let Some(queue) = self.queues.get_mut(target) else {
            return Vec::new();
        };
        let (kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(queue)
            .into_iter()
            .partition(|m| sending.contains(&m.id) || m.delivery_attempt.is_some());
        *queue = kept;
        self.prune(target);
        ordinary_attachments(&dropped)
    }

    /// `clearAllQueues`, with the same retention across all targets.
    pub fn clear_all(&mut self) -> Vec<String> {
        let targets: Vec<QueueTarget> = self.queues.keys().cloned().collect();
        let mut orphaned = Vec::new();
        for target in targets {
            orphaned.extend(self.clear_queue(&target));
        }
        // Keep only claims whose entries remain.
        let queues = &self.queues;
        self.sending.retain(|target, ids| {
            ids.retain(|id| {
                queues
                    .get(target)
                    .is_some_and(|q| q.iter().any(|m| &m.id == id))
            });
            !ids.is_empty()
        });
        orphaned
    }

    /// The session was deleted: its queue can never be delivered. Drops
    /// everything, claimed or not, and all bookkeeping for the target.
    /// Returns uploads the caller may delete.
    pub fn drop_target(&mut self, target: &QueueTarget) -> Vec<String> {
        self.sending.remove(target);
        self.in_flight.remove(target);
        self.send_failures.remove(target);
        self.hydrate_failures.remove(target);
        self.queues
            .remove(target)
            .map_or_else(Vec::new, |q| ordinary_attachments(&q))
    }

    // -- claims and attempts -----------------------------------------------------

    /// `markSending`.
    pub fn mark_sending(&mut self, target: &QueueTarget, id: &str) {
        let ids = self.sending.entry(target.clone()).or_default();
        if !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        }
    }

    /// `clearSending`.
    pub fn clear_sending(&mut self, target: &QueueTarget, id: &str) {
        if let Some(ids) = self.sending.get_mut(target) {
            ids.retain(|i| i != id);
            if ids.is_empty() {
                self.sending.remove(target);
            }
        }
    }

    /// `claimQueuedMessage`: atomically claim one entry for delivery. `None`
    /// when it is already claimed, missing, carries an uncertain attempt
    /// (check status first), or the runtime/epoch does not match. A confirmed
    /// failure does not block a claim: an explicit steer may retry it.
    pub fn claim(
        &mut self,
        target: &QueueTarget,
        id: &str,
        ctx: SendContext<'_>,
    ) -> Option<QueuedMessage> {
        if self.is_sending(target, id) {
            return None;
        }
        let found = self.queue_for(target).iter().find(|m| m.id == id)?;
        if target.runtime_key != ctx.runtime_key || ctx.stream_epoch.is_none() {
            return None;
        }
        if found.delivery_attempt.is_some() {
            return None;
        }
        let claimed = found.clone();
        self.mark_sending(target, id);
        Some(claimed)
    }

    /// `getAutoSendCandidate`: the oldest auto-sendable entry, or `None` when
    /// the scan must hold. Skips confirmed failures; holds the whole queue
    /// behind an earlier claimed or uncertain entry (FIFO).
    pub fn auto_send_candidate(
        &self,
        target: &QueueTarget,
        ctx: SendContext<'_>,
    ) -> Option<&QueuedMessage> {
        if target.runtime_key != ctx.runtime_key || ctx.stream_epoch.is_none() {
            return None;
        }
        for message in self.queue_for(target) {
            if self.is_sending(target, &message.id) || message.delivery_attempt.is_some() {
                return None;
            }
            if message.send_failed {
                continue;
            }
            return Some(message);
        }
        None
    }

    /// `markDeliveryAttempt`: record the persisted attempt before the send
    /// can deliver. Clears a prior failure label. `None` for another runtime,
    /// without an epoch, or for an unknown entry.
    pub fn mark_delivery_attempt(
        &mut self,
        target: &QueueTarget,
        id: &str,
        kind: SendKind,
        ctx: SendContext<'_>,
    ) -> Option<DeliveryAttempt> {
        if target.runtime_key != ctx.runtime_key {
            return None;
        }
        let epoch = ctx.stream_epoch?;
        let entry = self.entry_mut(target, id)?;
        if let Some(existing) = &entry.delivery_attempt
            && existing.kind == kind
            && existing.operation_id == id
            && existing.stream_epoch.as_deref() == Some(epoch)
            && !entry.send_failed
        {
            return Some(existing.clone());
        }
        let attempt = DeliveryAttempt {
            kind,
            operation_id: id.to_string(),
            stream_epoch: Some(epoch.to_string()),
        };
        entry.delivery_attempt = Some(attempt.clone());
        entry.send_failed = false;
        Some(attempt)
    }

    /// `markSendFailed`: a confirmed rejection.
    pub fn mark_send_failed(&mut self, target: &QueueTarget, id: &str) {
        if let Some(entry) = self.entry_mut(target, id)
            && !(entry.send_failed && entry.delivery_attempt.is_none())
        {
            entry.delivery_attempt = None;
            entry.send_failed = true;
        }
    }

    /// `releaseRefusedSend`: the server refused before anything ran. The entry
    /// stays queued with no failure label.
    pub fn release_refused_send(&mut self, target: &QueueTarget, id: &str) {
        if let Some(entry) = self.entry_mut(target, id) {
            entry.delivery_attempt = None;
        }
    }

    /// `markSendUnconfirmed`: ensure an attempt exists so reload holds. Never
    /// sets the failure label, never replays.
    pub fn mark_send_unconfirmed(
        &mut self,
        target: &QueueTarget,
        id: &str,
        kind: SendKind,
        stream_epoch: Option<&str>,
    ) {
        if let Some(entry) = self.entry_mut(target, id)
            && entry.delivery_attempt.is_none()
        {
            entry.delivery_attempt = Some(DeliveryAttempt {
                kind,
                operation_id: id.to_string(),
                stream_epoch: stream_epoch.map(str::to_string),
            });
        }
    }

    /// `requeueWithNewIntent`: replace a held uncertain intent after an
    /// explicit user decision. New id, no attempt, no failure label. Never
    /// called by the scan. `None` without a current runtime and epoch, while
    /// claimed, or without an attempt.
    pub fn requeue_with_new_intent(
        &mut self,
        target: &QueueTarget,
        id: &str,
        ctx: SendContext<'_>,
    ) -> Option<String> {
        if target.runtime_key != ctx.runtime_key || ctx.stream_epoch.is_none() {
            return None;
        }
        if self.is_sending(target, id) {
            return None;
        }
        let entry = self.entry_mut(target, id)?;
        entry.delivery_attempt.as_ref()?;
        let new_id = new_queue_id();
        entry.id.clone_from(&new_id);
        entry.delivery_attempt = None;
        entry.send_failed = false;
        Some(new_id)
    }

    /// `completeQueuedSend`: remove a claimed entry after confirmed acceptance
    /// and release its claim. The only remover allowed while claimed. Uploads
    /// are not deleted: they are now part of the turn.
    pub fn complete(&mut self, target: &QueueTarget, id: &str) {
        if let Some(queue) = self.queues.get_mut(target) {
            queue.retain(|m| m.id != id);
        }
        self.prune(target);
        self.clear_sending(target, id);
        if self
            .send_failures
            .get(target)
            .is_some_and(|(failed_id, _)| failed_id == id)
        {
            self.send_failures.remove(target);
        }
    }

    /// The state to show for the current attempt, for a receipt check. `None`
    /// when the entry is gone (a send just completed) or has no attempt.
    pub fn attempt_for_check(&self, target: &QueueTarget, id: &str) -> Option<&DeliveryAttempt> {
        self.queue_for(target)
            .iter()
            .find(|m| m.id == id)?
            .delivery_attempt
            .as_ref()
    }

    /// Apply a receipt query result (Check status). Only an accepted receipt
    /// removes the entry; nothing is ever resent.
    pub fn apply_receipt(
        &mut self,
        target: &QueueTarget,
        id: &str,
        status: ReceiptStatus,
    ) -> ReceiptNotice {
        match status {
            ReceiptStatus::Accepted => {
                self.complete(target, id);
                ReceiptNotice::Completed
            }
            ReceiptStatus::Pending => ReceiptNotice::Pending,
            ReceiptStatus::Unknown => ReceiptNotice::Unknown,
        }
    }

    // -- sending -------------------------------------------------------------------

    /// The auto-send scan for one target (`dispatchSessionQueue`). Call on
    /// live lifecycle edges, connection changes, queue changes, focus changes
    /// and at every returned wake time; never on token deltas.
    ///
    /// On `Dispatch` the entry is claimed and its attempt recorded; perform
    /// the send and report with [`Self::send_finished`]. On `DemandHydration`
    /// hydrate and report with [`Self::hydration_settled`].
    pub fn next_auto_send(&mut self, target: &QueueTarget, input: &AutoSendInput<'_>) -> AutoSend {
        let now = input.now_ms;
        if self.queue_for(target).is_empty() {
            return AutoSend::Hold(Hold::EmptyQueue);
        }
        if target.runtime_key != input.ctx.runtime_key {
            return AutoSend::Hold(Hold::StaleRuntime);
        }
        if self.in_flight.contains(target) {
            return AutoSend::Hold(Hold::InFlight);
        }
        if let Some(until) = input.abort_hold_until_ms {
            return AutoSend::WakeAt(until);
        }
        match resolve_readiness(&input.gate) {
            Readiness::Busy => return AutoSend::Hold(Hold::Busy),
            Readiness::Unknown { demand: false } => return AutoSend::Hold(Hold::Unavailable),
            Readiness::Unknown { demand: true } => {
                // Backoff precedes the demand so a failing hydrate cannot loop.
                if let Some(failure) = self.hydrate_failures.get(target)
                    && now < failure.next_attempt_at_ms
                {
                    return AutoSend::WakeAt(failure.next_attempt_at_ms);
                }
                self.in_flight.insert(target.clone());
                return AutoSend::DemandHydration;
            }
            Readiness::Ready => {}
        }

        let Some(peeked) = self.auto_send_candidate(target, input.ctx) else {
            return AutoSend::Hold(Hold::NoCandidate);
        };
        let peeked_id = peeked.id.clone();

        // Backoff applies only to the message that was refused; a failure
        // recorded for another message is stale.
        match self.send_failures.get(target) {
            Some((failed_id, failure)) if *failed_id != peeked_id => {
                let _ = failure;
                self.send_failures.remove(target);
            }
            Some((_, failure)) if now < failure.next_attempt_at_ms => {
                return AutoSend::WakeAt(failure.next_attempt_at_ms);
            }
            _ => {}
        }

        let Some(claimed) = self.claim(target, &peeked_id, input.ctx) else {
            return AutoSend::Hold(Hold::NoCandidate);
        };
        // Captured config as-is; fall back to the current one only for
        // legacy entries that predate capture. A captured entry without a
        // variant stays variant-less.
        let config = claimed
            .send_config
            .clone()
            .filter(|c| !c.provider_id.is_empty() && !c.model_id.is_empty())
            .or_else(|| {
                input
                    .fallback_config
                    .filter(|c| !c.provider_id.is_empty() && !c.model_id.is_empty())
                    .cloned()
            });
        let Some(config) = config else {
            // Config may still be loading: release the claim and retry.
            self.clear_sending(target, &claimed.id);
            return AutoSend::WakeAt(now + RETRY_BASE_DELAY_MS);
        };

        // The attempt is recorded before the send can deliver, so a reload
        // holds instead of resending an uncertain delivery.
        let Some(attempt) =
            self.mark_delivery_attempt(target, &claimed.id, SendKind::FollowUp, input.ctx)
        else {
            self.clear_sending(target, &claimed.id);
            return AutoSend::Hold(Hold::NoCandidate);
        };
        self.in_flight.insert(target.clone());
        AutoSend::Dispatch(Box::new(Dispatch {
            target: target.clone(),
            origin: Origin::Auto,
            operation_id: claimed.id.clone(),
            kind: SendKind::FollowUp,
            content: claimed.content,
            attachments: claimed.attachments,
            config: Some(config),
            stream_epoch: attempt.stream_epoch.unwrap_or_default(),
        }))
    }

    /// A hydration demanded by [`AutoSend::DemandHydration`] ended. Always
    /// re-run the scan afterwards. Returns a wake time when backoff applies.
    pub fn hydration_settled(
        &mut self,
        target: &QueueTarget,
        outcome: HydrationOutcome,
        now_ms: f64,
    ) -> Option<f64> {
        self.in_flight.remove(target);
        match outcome {
            HydrationOutcome::Hydrated | HydrationOutcome::RowGone => {
                self.hydrate_failures.remove(target);
                None
            }
            HydrationOutcome::Failed => {
                let failures = self.hydrate_failures.get(target).map_or(0, |f| f.failures) + 1;
                let next = now_ms + retry_delay_ms(failures);
                self.hydrate_failures.insert(
                    target.clone(),
                    AutoSendFailure {
                        failures,
                        next_attempt_at_ms: next,
                    },
                );
                Some(next)
            }
        }
    }

    /// "Send now" (Steer) on one chip (`handleQueuedMessageSend`): claims the
    /// entry and records a steer attempt, whatever the session phase; the
    /// daemon decides whether that starts a turn or steers the running one.
    /// The caller must not call this while an extension command runs
    /// (`ChipView::can_send_now`). The captured config is used as-is.
    pub fn begin_send_now(
        &mut self,
        target: &QueueTarget,
        id: &str,
        ctx: SendContext<'_>,
    ) -> Result<Dispatch, SendNowRefused> {
        let claimed = self
            .claim(target, id, ctx)
            .ok_or(SendNowRefused::NotClaimable)?;
        let Some(attempt) = self.mark_delivery_attempt(target, id, SendKind::Steer, ctx) else {
            self.mark_send_unconfirmed(target, id, SendKind::Steer, ctx.stream_epoch);
            self.clear_sending(target, id);
            return Err(SendNowRefused::NoEpoch);
        };
        Ok(Dispatch {
            target: target.clone(),
            origin: Origin::SendNow,
            operation_id: claimed.id,
            kind: SendKind::Steer,
            content: claimed.content,
            attachments: claimed.attachments,
            config: claimed.send_config,
            stream_epoch: attempt.stream_epoch.unwrap_or_default(),
        })
    }

    /// Apply how a dispatched send ended. Always releases the claim (and the
    /// in-flight guard for an auto send). Re-run the scan afterwards.
    pub fn send_finished(
        &mut self,
        dispatch: &Dispatch,
        result: QueuedSendResult,
        now_ms: f64,
    ) -> SendFinished {
        let target = &dispatch.target;
        let id = dispatch.operation_id.as_str();
        let auto = dispatch.origin == Origin::Auto;
        let mut finished = SendFinished::default();
        match result {
            QueuedSendResult::Accepted => self.complete(target, id),
            QueuedSendResult::Rejected => {
                // Confirmed rejection: no retry loop; an explicit steer may
                // retry; later entries still send. A send-now rejection gets
                // its own error toast from the caller.
                self.mark_send_failed(target, id);
                finished.notice = auto.then_some(Notice::Failed);
            }
            QueuedSendResult::Unconfirmed => {
                // Never auto-resent, never resent across kinds.
                self.mark_send_unconfirmed(
                    target,
                    id,
                    dispatch.kind.clone(),
                    Some(dispatch.stream_epoch.as_str()).filter(|e| !e.is_empty()),
                );
                finished.notice = Some(Notice::Uncertain);
            }
            QueuedSendResult::RefusedSwitching | QueuedSendResult::NotSent => {
                let prior = match self.send_failures.get(target) {
                    Some((failed_id, f)) if failed_id == id => f.failures,
                    _ => 0,
                };
                let failures = prior + 1;
                let next = now_ms + retry_delay_ms(failures);
                self.release_refused_send(target, id);
                self.send_failures.insert(
                    target.clone(),
                    (
                        id.to_string(),
                        AutoSendFailure {
                            failures,
                            next_attempt_at_ms: next,
                        },
                    ),
                );
                finished.wake_at_ms = Some(next);
            }
            QueuedSendResult::SessionDeleted => {
                finished.orphaned_attachments = self.drop_target(target);
            }
        }
        self.clear_sending(target, id);
        if auto {
            self.in_flight.remove(target);
        }
        finished
    }

    // -- chips -----------------------------------------------------------------------

    /// What the chips above the composer show for one target. `checking` are
    /// ids with a receipt query in flight (UI-local); `can_steer` is false
    /// while an extension command runs.
    pub fn chips(
        &self,
        target: &QueueTarget,
        checking: &[String],
        can_steer: bool,
    ) -> Vec<ChipView> {
        self.queue_for(target)
            .iter()
            .map(|message| {
                let sending = self.is_sending(target, &message.id);
                let is_checking = checking.contains(&message.id);
                let attempted = message.delivery_attempt.is_some();
                let busy = sending || is_checking;
                let state = if sending {
                    ChipState::Sending
                } else if is_checking {
                    ChipState::Checking
                } else if message.send_failed {
                    ChipState::Failed
                } else if attempted {
                    ChipState::Uncertain
                } else {
                    ChipState::Normal
                };
                ChipView {
                    id: message.id.clone(),
                    first_line: chip_first_line(&message.content),
                    attachment_count: message.attachments.len(),
                    state,
                    can_edit: !busy,
                    can_remove: !busy,
                    can_send_now: !busy && !attempted && can_steer,
                    can_check: !busy && attempted,
                }
            })
            .collect()
    }

    // -- persistence -----------------------------------------------------------------

    /// What React persists (`partialize`): queues, quarantined legacy queues
    /// and the follow-up behaviour. Transient claims, in-flight guards and
    /// backoff are dropped; delivery attempts and failure labels are kept.
    pub fn to_persisted(&self) -> Value {
        let queues: Map<String, Value> = self
            .queues
            .iter()
            .map(|(target, queue)| (target.key(), messages_to_json(queue)))
            .collect();
        let quarantined: Map<String, Value> = self
            .quarantined_legacy
            .iter()
            .map(|(key, queue)| (key.clone(), messages_to_json(queue)))
            .collect();
        json!({
            "version": PERSIST_VERSION,
            "queuedMessages": queues,
            "quarantinedLegacyMessages": quarantined,
            "followUpBehavior": behavior_str(self.follow_up_behavior),
        })
    }

    /// `migrateMessageQueueState` plus parsing. Version below 2 quarantines the
    /// old session-keyed queues. A malformed top level is an error, never an
    /// empty queue; malformed individual entries are skipped and counted.
    pub fn from_persisted(value: &Value) -> Result<Loaded, PersistError> {
        let object = value.as_object().ok_or(PersistError::Malformed)?;
        let version = object
            .get("version")
            .and_then(Value::as_u64)
            .ok_or(PersistError::Malformed)?;
        if version > PERSIST_VERSION {
            return Err(PersistError::NewerVersion(version));
        }
        let mut dropped = 0usize;
        let mut queue = MessageQueue::new();

        let mut read_map = |name: &str| -> Result<Vec<(String, Vec<QueuedMessage>)>, PersistError> {
            let Some(entry) = object.get(name) else {
                return Ok(Vec::new());
            };
            let map = entry.as_object().ok_or(PersistError::Malformed)?;
            let mut out = Vec::new();
            for (key, list) in map {
                let list = list.as_array().ok_or(PersistError::Malformed)?;
                let mut messages = Vec::new();
                for item in list {
                    match message_from_json(item) {
                        Some(message) => messages.push(message),
                        None => dropped += 1,
                    }
                }
                out.push((key.clone(), messages));
            }
            Ok(out)
        };

        let queued = read_map("queuedMessages")?;
        let quarantined = read_map("quarantinedLegacyMessages")?;

        for (key, messages) in quarantined {
            if !messages.is_empty() {
                queue.quarantined_legacy.insert(key, messages);
            }
        }
        for (key, messages) in queued {
            if messages.is_empty() {
                continue;
            }
            if version < 2 {
                queue.quarantined_legacy.insert(key, messages);
            } else if let Some(target) = QueueTarget::parse_key(&key) {
                queue.queues.insert(target, messages);
            } else {
                // A key that no longer parses is kept, not lost.
                queue.quarantined_legacy.insert(key, messages);
            }
        }
        queue.follow_up_behavior = normalize_follow_up_behavior(
            object.get("followUpBehavior").and_then(Value::as_str),
            object.get("queueModeEnabled").and_then(Value::as_bool),
        );
        Ok(Loaded {
            queue,
            dropped_entries: dropped,
        })
    }
}

fn messages_to_json(queue: &[QueuedMessage]) -> Value {
    Value::Array(queue.iter().map(message_to_json).collect())
}

fn message_to_json(message: &QueuedMessage) -> Value {
    let mut object = Map::new();
    object.insert("id".into(), json!(message.id));
    object.insert("content".into(), json!(message.content));
    object.insert("attachments".into(), json!(message.attachments));
    object.insert("createdAt".into(), json!(message.created_at_ms));
    if let Some(config) = &message.send_config {
        let mut c = Map::new();
        c.insert("providerID".into(), json!(config.provider_id));
        c.insert("modelID".into(), json!(config.model_id));
        if let Some(agent) = &config.agent {
            c.insert("agent".into(), json!(agent));
        }
        if let Some(variant) = &config.variant {
            c.insert("variant".into(), json!(variant));
        }
        object.insert("sendConfig".into(), Value::Object(c));
    }
    if let Some(attempt) = &message.delivery_attempt {
        let mut a = Map::new();
        a.insert("kind".into(), json!(attempt.kind.as_str()));
        a.insert("operationId".into(), json!(attempt.operation_id));
        if let Some(epoch) = &attempt.stream_epoch {
            a.insert("streamEpoch".into(), json!(epoch));
        }
        object.insert("deliveryAttempt".into(), Value::Object(a));
    }
    if message.send_failed {
        object.insert("sendFailed".into(), json!(true));
    }
    Value::Object(object)
}

fn string_field(object: &Map<String, Value>, name: &str) -> Option<String> {
    object.get(name).and_then(Value::as_str).map(str::to_string)
}

fn message_from_json(value: &Value) -> Option<QueuedMessage> {
    let object = value.as_object()?;
    let id = string_field(object, "id").filter(|id| !id.is_empty())?;
    let content = string_field(object, "content").unwrap_or_default();
    let attachments = match object.get("attachments") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    let send_config = object
        .get("sendConfig")
        .and_then(Value::as_object)
        .and_then(|c| {
            Some(SendConfig {
                provider_id: string_field(c, "providerID")?,
                model_id: string_field(c, "modelID")?,
                agent: string_field(c, "agent"),
                variant: string_field(c, "variant"),
            })
        });
    let delivery_attempt = match object.get("deliveryAttempt") {
        None | Some(Value::Null) => None,
        Some(attempt) => {
            let a = attempt.as_object()?;
            Some(DeliveryAttempt {
                kind: SendKind::from_wire(&string_field(a, "kind")?),
                operation_id: string_field(a, "operationId")?,
                stream_epoch: string_field(a, "streamEpoch"),
            })
        }
    };
    Some(QueuedMessage {
        id,
        content,
        attachments,
        created_at_ms: object
            .get("createdAt")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        send_config,
        delivery_attempt,
        send_failed: object.get("sendFailed").and_then(Value::as_bool) == Some(true),
    })
}

#[cfg(test)]
mod tests;
