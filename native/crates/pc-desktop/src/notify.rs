//! Client-side notification rules.
//!
//! What the React/Electron app does, as pure state machines:
//!
//! - `sync/notification-store.ts`: unseen turn-complete/error records,
//!   `dispatchSessionNotification` (completion/error), `dispatchInputNeededNotification`
//!   and `inputNeededNotificationTag`;
//! - `apps/pi-session-store.ts` `promoteSession`: a notification fires only
//!   on an active-to-settled transition, and the unseen record only when the
//!   session is not the selected one;
//! - `components/chat/inputAlertDecision.ts` and `NeedsInputAlerts.tsx`:
//!   when a needs-input request toasts and/or notifies, and when its alerts
//!   are dismissed;
//! - `packages/electron/main.mjs` `maybeShowNativeNotification` and
//!   `claimNativeNotification`: `requireHidden` suppression while a window is
//!   focused, and the 5 s same-tag dedupe.
//!
//! Nothing here touches the OS. The shell passes catalog snapshots, window
//! focus and settings in, and shows the returned [`Notification`]s.
//!
//! Invariants (see `sync-state-invariants`): transitions are derived from two
//! authoritative snapshots with a baseline, never from a row disappearing,
//! never from `Unknown` pending input, and never from the first snapshot.
//! Deletions arrive as explicit [`Notifier::session_deleted`] calls.

use std::collections::{BTreeMap, HashMap, HashSet};

use pc_sync::catalog::{Catalog, PendingInput};
use pc_sync::model::Lifecycle;
use serde::{Deserialize, Serialize};

use pc_protocol::enums::PendingInputKind;

/// Same-tag notifications within this window are dropped (`NATIVE_NOTIFICATION_DEDUPE_TTL_MS`).
pub const DEDUPE_TTL_MS: f64 = 5000.0;
/// Needs-input alerts older than this are replay bursts (`PENDING_INPUT_MAX_ALERT_AGE_MS`).
pub const PENDING_INPUT_MAX_ALERT_AGE_MS: f64 = 10.0 * 60.0 * 1000.0;
/// Unseen records kept (`MAX_NOTIFICATIONS`) and their lifetime (`NOTIFICATION_TTL_MS`, 30 days).
pub const MAX_UNSEEN_RECORDS: usize = 500;
pub const UNSEEN_TTL_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

pub const COMPLETION_TITLE: &str = "Work completed";
pub const ERROR_TITLE: &str = "Work failed";
pub const INPUT_TITLE: &str = "Input needed";
pub const APPROVAL_TITLE: &str = "Approval needed";
pub const DEFAULT_SESSION_BODY: &str = "Open PiChamber to review the session.";
pub const DEFAULT_INPUT_BODY: &str = "Open PiChamber to answer.";
pub const UNTITLED_SESSION: &str = "Untitled session";

/// `notificationMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationMode {
    /// Notify even while a PiChamber window is focused.
    Always,
    /// Only while no PiChamber window is focused.
    #[default]
    HiddenOnly,
}

/// The notification-related UI settings, with the app's defaults
/// (`useUIStore`): native notifications off, hidden-only, every event on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotifySettings {
    pub native_notifications_enabled: bool,
    pub notification_mode: NotificationMode,
    pub notify_on_completion: bool,
    pub notify_on_error: bool,
    /// An absent value behaves like the default `true`; only an explicit
    /// `false` disables it.
    pub notify_on_input_needed: bool,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self {
            native_notifications_enabled: false,
            notification_mode: NotificationMode::HiddenOnly,
            notify_on_completion: true,
            notify_on_error: true,
            notify_on_input_needed: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    Completion,
    Error,
    Input,
}

impl NotificationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completion => "completion",
            Self::Error => "error",
            Self::Input => "input",
        }
    }
}

/// One OS notification to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub session_id: String,
    pub directory: Option<String>,
    pub title: String,
    pub body: String,
    pub kind: NotificationKind,
    /// Stable tag. Same-tag notifications replace each other at the OS and
    /// are dropped inside the 5 s dedupe window. Only `input` tags are
    /// closeable (see [`crate::tags`]).
    pub tag: String,
}

/// A toast the UI should raise for a needs-input request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputToast {
    pub session_id: String,
    pub directory: Option<String>,
    /// `Input needed` or `Approval needed`.
    pub title: String,
    /// Session display label.
    pub label: String,
}

/// Alerts to remove for a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dismissal {
    pub session_id: String,
    /// Close this OS notification (by tag).
    pub close_tag: Option<String>,
    /// Dismiss the session's toast.
    pub dismiss_toast: bool,
}

/// What the window looks like to the user right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowContext {
    /// The session selected in the UI (`selectedSessionId`).
    pub current_session_id: Option<String>,
    /// The app window is visible (`document.visibilityState`).
    pub visible: bool,
    /// Any PiChamber window has focus.
    pub focused: bool,
}

// ---------------------------------------------------------------------------
// Needs-input decision (`inputAlertDecision.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAlertDecision {
    None,
    Toast,
    ToastAndNotify,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputAlertContext {
    /// The needing session is the one currently shown.
    pub is_current: bool,
    pub visible: bool,
    pub focused: bool,
    pub mode: NotificationMode,
    /// Skew-corrected request age. Slightly negative values are clamped to
    /// fresh, since a client clock behind the server makes a fresh request
    /// look like it comes from the future.
    pub age_ms: f64,
}

/// Pure routing for a newly opened pending-input request. The dock strip
/// already shows the state when the session is current and the app is
/// visible and focused, so that case stays quiet; a hidden/unfocused app (or
/// `always` mode for a background session) also raises an OS notification.
pub fn decide_input_alert(context: &InputAlertContext) -> InputAlertDecision {
    if !context.age_ms.is_finite() {
        return InputAlertDecision::None;
    }
    if context.age_ms.max(0.0) > PENDING_INPUT_MAX_ALERT_AGE_MS {
        return InputAlertDecision::None;
    }
    if context.is_current && context.visible && context.focused {
        return InputAlertDecision::None;
    }
    if !context.visible
        || !context.focused
        || (context.mode == NotificationMode::Always && !context.is_current)
    {
        return InputAlertDecision::ToastAndNotify;
    }
    InputAlertDecision::Toast
}

/// `toClientTimestamp`: convert a server timestamp into client time using the
/// server's clock sample; without a sample the raw value is kept.
pub fn to_client_timestamp(
    server_ts: f64,
    server_now: Option<f64>,
    client_now: f64,
) -> Option<f64> {
    if !server_ts.is_finite() {
        return None;
    }
    match server_now {
        Some(now) if now.is_finite() => Some(server_ts - (now - client_now)),
        _ => Some(server_ts),
    }
}

/// `inputNeededNotificationTag`.
pub fn input_notification_tag(session_id: &str, since: f64) -> String {
    format!("pichamber:input:{session_id}:{}", js_number(since))
}

/// Tag for a completion/error notification (`pichamber:<kind>:<id>:<sequence>`).
pub fn session_notification_tag(kind: NotificationKind, session_id: &str, sequence: u64) -> String {
    format!("pichamber:{}:{session_id}:{sequence}", kind.as_str())
}

/// Print a number the way JS template strings do for whole values.
fn js_number(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

// ---------------------------------------------------------------------------
// Catalog snapshots
// ---------------------------------------------------------------------------

/// What a notification rule needs of a session row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// `busy`/`retry`: a turn is running.
    Active,
    Idle,
    Error,
    /// Interrupted by the user: settles without a notification.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionView {
    pub directory: String,
    pub title: Option<String>,
    pub phase: Phase,
    pub pending_input: PendingInput,
}

/// Visible catalog rows by id, for before/after comparison.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogSnapshot(pub BTreeMap<String, SessionView>);

impl CatalogSnapshot {
    pub fn from_catalog(catalog: &Catalog) -> Self {
        Self(
            catalog
                .entries()
                .map(|entry| {
                    let phase = match &entry.lifecycle {
                        l if l.is_active() => Phase::Active,
                        Lifecycle::Error => Phase::Error,
                        Lifecycle::Interrupted => Phase::Interrupted,
                        _ => Phase::Idle,
                    };
                    (
                        entry.id.clone(),
                        SessionView {
                            directory: entry.directory.clone(),
                            title: entry.title.clone(),
                            phase,
                            pending_input: entry.pending_input.clone(),
                        },
                    )
                })
                .collect(),
        )
    }
}

/// Inputs to one [`Notifier::observe`] call.
#[derive(Debug, Clone)]
pub struct Observe<'a> {
    pub window: &'a WindowContext,
    pub settings: &'a NotifySettings,
    /// Epoch ms on the client.
    pub now_ms: f64,
    /// Server clock sample for skew correction, when the event had one.
    pub server_now: Option<f64>,
    /// Stream sequence of the latest event per session; the tag of a
    /// completion/error notification carries it so a new turn never shares a
    /// tag with the last. Missing entries use 0.
    pub sequences: &'a HashMap<String, u64>,
}

/// Result of [`Notifier::observe`] and the explicit event methods.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub notifications: Vec<Notification>,
    pub toasts: Vec<InputToast>,
    pub dismissals: Vec<Dismissal>,
}

impl Outcome {
    pub fn is_empty(&self) -> bool {
        self.notifications.is_empty() && self.toasts.is_empty() && self.dismissals.is_empty()
    }

    fn extend(&mut self, other: Outcome) {
        self.notifications.extend(other.notifications);
        self.toasts.extend(other.toasts);
        self.dismissals.extend(other.dismissals);
    }
}

/// A session turn that just ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSettled {
    pub session_id: String,
    pub directory: Option<String>,
    pub title: Option<String>,
    pub sequence: u64,
    /// `lifecycle: error` or `session.error`.
    pub error: bool,
}

/// A needs-input request opened.
#[derive(Debug, Clone, PartialEq)]
pub struct InputOpened {
    pub session_id: String,
    pub directory: Option<String>,
    /// Session display label (title, or the app's fallback label).
    pub label: String,
    /// Server time of the oldest open request.
    pub since: f64,
    pub kind: PendingInputKind,
}

#[derive(Debug, Clone, PartialEq)]
struct Unseen {
    session_id: String,
    directory: Option<String>,
    error: bool,
    time: f64,
    viewed: bool,
}

/// Notification state: unseen records, raised alerts and the dedupe window.
#[derive(Debug, Default)]
pub struct Notifier {
    unseen: Vec<Unseen>,
    claims: HashMap<String, f64>,
    /// session -> tag of the raised needs-input OS notification.
    raised_tags: HashMap<String, String>,
    /// Sessions with a raised needs-input toast.
    raised_toasts: HashSet<String>,
    baseline: Option<CatalogSnapshot>,
}

impl Notifier {
    pub fn new() -> Self {
        Self::default()
    }

    // ---- unseen records (`useNotificationStore`) --------------------------

    pub fn session_unseen_count(&self, session_id: &str) -> u32 {
        count(
            self.unseen
                .iter()
                .filter(|n| !n.viewed && n.session_id == session_id),
        )
    }

    pub fn session_has_error(&self, session_id: &str) -> bool {
        self.unseen
            .iter()
            .any(|n| !n.viewed && n.error && n.session_id == session_id)
    }

    pub fn project_unseen_count(&self, directory: &str) -> u32 {
        count(
            self.unseen
                .iter()
                .filter(|n| !n.viewed && n.directory.as_deref() == Some(directory)),
        )
    }

    pub fn project_has_error(&self, directory: &str) -> bool {
        self.unseen
            .iter()
            .any(|n| !n.viewed && n.error && n.directory.as_deref() == Some(directory))
    }

    pub fn mark_session_viewed(&mut self, session_id: &str) {
        for n in self
            .unseen
            .iter_mut()
            .filter(|n| n.session_id == session_id)
        {
            n.viewed = true;
        }
    }

    pub fn mark_project_viewed(&mut self, directory: &str) {
        for n in self
            .unseen
            .iter_mut()
            .filter(|n| n.directory.as_deref() == Some(directory))
        {
            n.viewed = true;
        }
    }

    /// `notifySessionTurnComplete`: one unseen record per session until it is
    /// viewed.
    fn record_unseen(&mut self, settled: &TurnSettled, now_ms: f64) {
        if self.session_unseen_count(&settled.session_id) > 0 {
            return;
        }
        self.unseen.push(Unseen {
            session_id: settled.session_id.clone(),
            directory: settled.directory.clone(),
            error: settled.error,
            time: now_ms,
            viewed: false,
        });
        // `pruneNotifications`: drop expired, then keep the newest 500.
        self.unseen.retain(|n| n.time >= now_ms - UNSEEN_TTL_MS);
        if self.unseen.len() > MAX_UNSEEN_RECORDS {
            let excess = self.unseen.len() - MAX_UNSEEN_RECORDS;
            self.unseen.drain(..excess);
        }
    }

    // ---- delivery (Electron `maybeShowNativeNotification`) -----------------

    fn deliver(
        &mut self,
        notification: Notification,
        require_hidden: bool,
        window: &WindowContext,
        now_ms: f64,
    ) -> Option<Notification> {
        if require_hidden && window.focused {
            return None;
        }
        // `claimNativeNotification`: sweep expired claims, then drop a repeat
        // of the same tag inside the window.
        self.claims.retain(|_, at| now_ms - *at <= DEDUPE_TTL_MS);
        let key = notification.tag.trim();
        if !key.is_empty() {
            if let Some(at) = self.claims.get(key)
                && now_ms - *at < DEDUPE_TTL_MS
            {
                return None;
            }
            self.claims.insert(key.to_owned(), now_ms);
        }
        Some(notification)
    }

    // ---- turn settled -----------------------------------------------------

    /// A turn ended (`promoteSession` active to settled with a lifecycle of
    /// `idle` or `error`, or a `session.error`). The caller guarantees the
    /// session was active before; [`Notifier::observe`] derives that from its
    /// baseline.
    pub fn turn_settled(
        &mut self,
        settled: &TurnSettled,
        window: &WindowContext,
        settings: &NotifySettings,
        now_ms: f64,
    ) -> Option<Notification> {
        if window.current_session_id.as_deref() != Some(settled.session_id.as_str()) {
            self.record_unseen(settled, now_ms);
        }
        if !settings.native_notifications_enabled {
            return None;
        }
        let kind = if settled.error {
            NotificationKind::Error
        } else {
            NotificationKind::Completion
        };
        let enabled = match kind {
            NotificationKind::Error => settings.notify_on_error,
            _ => settings.notify_on_completion,
        };
        if !enabled {
            return None;
        }
        let body = settled
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(DEFAULT_SESSION_BODY)
            .to_owned();
        let notification = Notification {
            session_id: settled.session_id.clone(),
            directory: settled.directory.clone(),
            title: if settled.error {
                ERROR_TITLE
            } else {
                COMPLETION_TITLE
            }
            .to_owned(),
            body,
            kind,
            tag: session_notification_tag(kind, &settled.session_id, settled.sequence),
        };
        let require_hidden = settings.notification_mode != NotificationMode::Always;
        self.deliver(notification, require_hidden, window, now_ms)
    }

    // ---- needs input ------------------------------------------------------

    /// A needs-input request opened (`session.input` `opened`). Decides the
    /// toast and the OS notification and remembers what was raised so
    /// [`Notifier::input_cleared`] can take it down.
    pub fn input_opened(
        &mut self,
        event: &InputOpened,
        window: &WindowContext,
        settings: &NotifySettings,
        now_ms: f64,
        server_now: Option<f64>,
    ) -> Outcome {
        let resolved = to_client_timestamp(event.since, server_now, now_ms).unwrap_or(event.since);
        let decision = decide_input_alert(&InputAlertContext {
            is_current: window.current_session_id.as_deref() == Some(event.session_id.as_str()),
            visible: window.visible,
            focused: window.focused,
            mode: settings.notification_mode,
            age_ms: now_ms - resolved,
        });
        let mut outcome = Outcome::default();
        if decision == InputAlertDecision::None {
            return outcome;
        }
        let title = if event.kind == PendingInputKind::Approval {
            APPROVAL_TITLE
        } else {
            INPUT_TITLE
        };
        self.raised_toasts.insert(event.session_id.clone());
        outcome.toasts.push(InputToast {
            session_id: event.session_id.clone(),
            directory: event.directory.clone(),
            title: title.to_owned(),
            label: event.label.clone(),
        });
        if decision == InputAlertDecision::ToastAndNotify {
            let tag = input_notification_tag(&event.session_id, event.since);
            // Remembered even when settings suppress the OS notification:
            // closing an absent notification is harmless.
            self.raised_tags
                .insert(event.session_id.clone(), tag.clone());
            if settings.native_notifications_enabled && settings.notify_on_input_needed {
                let body = match event.label.trim() {
                    "" => DEFAULT_INPUT_BODY,
                    label => label,
                };
                let notification = Notification {
                    session_id: event.session_id.clone(),
                    directory: event.directory.clone(),
                    title: title.to_owned(),
                    body: body.to_owned(),
                    kind: NotificationKind::Input,
                    tag,
                };
                let require_hidden = settings.notification_mode != NotificationMode::Always;
                outcome.notifications.extend(self.deliver(
                    notification,
                    require_hidden,
                    window,
                    now_ms,
                ));
            }
        }
        outcome
    }

    /// The session's pending input cleared (`cleared` transition), the user
    /// opened the session, or the session was deleted: take its alerts down.
    pub fn dismiss_session(&mut self, session_id: &str) -> Option<Dismissal> {
        let dismiss_toast = self.raised_toasts.remove(session_id);
        let close_tag = self.raised_tags.remove(session_id);
        (dismiss_toast || close_tag.is_some()).then(|| Dismissal {
            session_id: session_id.to_owned(),
            close_tag,
            dismiss_toast,
        })
    }

    pub fn input_cleared(&mut self, session_id: &str) -> Option<Dismissal> {
        self.dismiss_session(session_id)
    }

    /// The user opened a session: its alerts go away (the dock strip owns it
    /// now) and its unseen records are viewed (`setCurrentSession`).
    pub fn session_opened(&mut self, session_id: &str) -> Option<Dismissal> {
        self.mark_session_viewed(session_id);
        self.dismiss_session(session_id)
    }

    /// Explicit deletion event: forget the session entirely.
    pub fn session_deleted(&mut self, session_id: &str) -> Option<Dismissal> {
        self.unseen.retain(|n| n.session_id != session_id);
        self.dismiss_session(session_id)
    }

    /// Runtime switch or unmount: never leave another runtime's alerts up.
    /// Also drops the snapshot baseline, since the next snapshot belongs to a
    /// different authoritative scope.
    pub fn runtime_reset(&mut self) -> Vec<Dismissal> {
        let mut sessions: Vec<String> = self
            .raised_tags
            .keys()
            .chain(self.raised_toasts.iter())
            .cloned()
            .collect();
        sessions.sort();
        sessions.dedup();
        let dismissals = sessions
            .iter()
            .filter_map(|id| self.dismiss_session(id))
            .collect();
        self.unseen.clear();
        self.baseline = None;
        dismissals
    }

    // ---- snapshot diff ------------------------------------------------------

    /// Compare `after` with the previous snapshot and derive transitions.
    ///
    /// - The first call (or the first after [`Notifier::runtime_reset`]) only
    ///   establishes the baseline and returns nothing.
    /// - A session whose phase went from `Active` to `Idle`/`Error` settles a
    ///   turn. `Interrupted` settles silently.
    /// - A session whose pending input went from `Nothing` to `Waiting`, or
    ///   whose waiting request changed (`since` or `kind`), opens a needs-input
    ///   alert. `Unknown` and absent rows are not baselines, so they never
    ///   alert here; live `session.input` events call
    ///   [`Notifier::input_opened`] directly.
    /// - Pending input going from `Waiting` to `Nothing` dismisses.
    /// - Raised alerts whose session is known clear (`Nothing`) but not in the
    ///   needing set are dismissed (the stale reconciliation).
    ///
    /// Rows that disappear change nothing: a listing can drop rows without
    /// the session ending.
    pub fn observe(&mut self, after: CatalogSnapshot, env: &Observe<'_>) -> Outcome {
        let mut outcome = Outcome::default();
        let Some(before) = self.baseline.replace(after.clone()) else {
            return outcome;
        };
        for (id, now) in &after.0 {
            let prev = before.0.get(id);
            if let Some(prev) = prev
                && prev.phase == Phase::Active
                && matches!(now.phase, Phase::Idle | Phase::Error)
            {
                let settled = TurnSettled {
                    session_id: id.clone(),
                    directory: Some(now.directory.clone()),
                    title: now.title.clone(),
                    sequence: env.sequences.get(id).copied().unwrap_or(0),
                    error: now.phase == Phase::Error,
                };
                outcome.notifications.extend(self.turn_settled(
                    &settled,
                    env.window,
                    env.settings,
                    env.now_ms,
                ));
            }
            match (prev.map(|p| &p.pending_input), &now.pending_input) {
                (Some(PendingInput::Nothing), PendingInput::Waiting(p)) => {
                    outcome.extend(self.open_from_diff(id, now, p, env));
                }
                (Some(PendingInput::Waiting(old)), PendingInput::Waiting(p))
                    if old.since != p.since || old.kind != p.kind =>
                {
                    outcome.extend(self.open_from_diff(id, now, p, env));
                }
                (Some(PendingInput::Waiting(_)), PendingInput::Nothing) => {
                    outcome.dismissals.extend(self.input_cleared(id));
                }
                _ => {}
            }
        }
        // Stale reconciliation against the authoritative catalog.
        let needing: HashSet<&str> = after
            .0
            .iter()
            .filter(|(_, v)| matches!(v.pending_input, PendingInput::Waiting(_)))
            .map(|(id, _)| id.as_str())
            .collect();
        let mut raised: Vec<String> = self
            .raised_tags
            .keys()
            .chain(self.raised_toasts.iter())
            .cloned()
            .collect();
        raised.sort();
        raised.dedup();
        let stale = stale_needing_alert_sessions(&raised, &needing, |id| {
            after.0.get(id).map(|v| v.pending_input.clone())
        });
        for id in stale {
            outcome.dismissals.extend(self.dismiss_session(&id));
        }
        outcome
    }

    fn open_from_diff(
        &mut self,
        id: &str,
        now: &SessionView,
        pending: &pc_protocol::model::PendingInputSummary,
        env: &Observe<'_>,
    ) -> Outcome {
        let label = now
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(UNTITLED_SESSION)
            .to_owned();
        self.input_opened(
            &InputOpened {
                session_id: id.to_owned(),
                directory: Some(now.directory.clone()),
                label,
                since: pending.since,
                kind: pending.kind.clone(),
            },
            env.window,
            env.settings,
            env.now_ms,
            env.server_now,
        )
    }
}

fn count<'a>(iter: impl Iterator<Item = &'a Unseen>) -> u32 {
    u32::try_from(iter.count()).unwrap_or(u32::MAX)
}

/// `selectStaleNeedingAlertSessions`: raised sessions the catalog no longer
/// reports as needing input. `lookup` returns the row's pending input, or
/// `None` when the row is missing. Only a known `Nothing` is stale; unknown
/// state and missing rows are left alone (listings can drop rows without the
/// session ending; real deletions arrive as explicit events).
pub fn stale_needing_alert_sessions(
    raised: &[String],
    needing: &HashSet<&str>,
    lookup: impl Fn(&str) -> Option<PendingInput>,
) -> Vec<String> {
    raised
        .iter()
        .filter(|id| !needing.contains(id.as_str()))
        .filter(|id| matches!(lookup(id), Some(PendingInput::Nothing)))
        .cloned()
        .collect()
}

/// `selectRelabeledAlertToasts`: raised toasts whose session label changed
/// since they were shown (a session first learned from its `session.input`
/// event has no title yet; the toast follows once the catalog resolves it).
pub fn relabeled_alert_toasts<'a>(
    raised: impl IntoIterator<Item = (&'a str, &'a str)>,
    label_for: impl Fn(&str) -> String,
) -> Vec<(String, String)> {
    raised
        .into_iter()
        .filter_map(|(id, shown)| {
            let label = label_for(id);
            (label != shown).then(|| (id.to_owned(), label))
        })
        .collect()
}

#[cfg(test)]
mod tests;
