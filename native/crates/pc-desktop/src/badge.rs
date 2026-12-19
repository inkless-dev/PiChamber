//! Taskbar/dock badge count and tray state.
//!
//! Sources:
//! - needs-input count: `sync/pi-session-catalog.ts` `selectSessionsNeedingInput`
//!   and `components/chat/NeedsInputAlerts.tsx` `NeedsInputBadge`;
//! - per-window aggregation: `packages/electron/dock-badge.mjs`;
//! - attention rank and labels: `components/session/sidebar/sessionAttention.ts`;
//! - tray title, icon state, tooltip, row/approval labels and list caps:
//!   `packages/electron/tray.mjs`.
//!
//! What counts toward the **badge** is only sessions needing input (open
//! pending-input requests). Unread turn results and errors never raise the
//! count; they show in the tray icon and sidebar instead.

use std::collections::HashMap;

use pc_protocol::enums::PendingInputKind;
use pc_protocol::model::PendingInputSummary;
use pc_sync::catalog::{Catalog, PendingInput};

// ---------------------------------------------------------------------------
// Needs input
// ---------------------------------------------------------------------------

/// A session with open pending-input requests.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionNeedingInput {
    pub session_id: String,
    pub directory: String,
    pub pending: PendingInputSummary,
}

/// `selectSessionsNeedingInput`: every visible row whose pending input is
/// authoritatively `Waiting`, oldest request first, ties by id. Unknown
/// (never observed) pending input does not count. Archived rows are included,
/// as in the app: an archived session that is blocked still needs the user.
pub fn sessions_needing_input(catalog: &Catalog) -> Vec<SessionNeedingInput> {
    let mut result: Vec<SessionNeedingInput> = catalog
        .entries()
        .filter_map(|entry| match &entry.pending_input {
            PendingInput::Waiting(pending) => Some(SessionNeedingInput {
                session_id: entry.id.clone(),
                directory: entry.directory.clone(),
                pending: pending.clone(),
            }),
            PendingInput::Unknown | PendingInput::Nothing => None,
        })
        .collect();
    result.sort_by(|a, b| {
        a.pending
            .since
            .total_cmp(&b.pending.since)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    result
}

/// The runtime attention count: how many sessions need input.
pub fn attention_count(catalog: &Catalog) -> u32 {
    u32::try_from(sessions_needing_input(catalog).len()).unwrap_or(u32::MAX)
}

/// `NeedsInputBadge`: the dock-badge setting gates the desktop surface (send
/// 0 when disabled); other runtimes always reflect the true count.
pub fn effective_badge_count(count: u32, dock_badge_enabled: bool, desktop_shell: bool) -> u32 {
    if desktop_shell && !dock_badge_enabled {
        0
    } else {
        count
    }
}

/// `Needs approval` / `Needs input`, with the request count when above one.
pub fn format_needs_input_label(kind: &PendingInputKind, count: u32) -> String {
    let base = if *kind == PendingInputKind::Approval {
        "Needs approval"
    } else {
        "Needs input"
    };
    if count > 1 {
        format!("{base} ({count} requests)")
    } else {
        base.to_owned()
    }
}

/// Accessible label for a collapsed surface hiding sessions needing input.
pub fn format_sessions_needing_input_label(count: usize) -> String {
    if count == 1 {
        "A session needs input".to_owned()
    } else {
        format!("{count} sessions need input")
    }
}

/// Shared session attention rank for every session list surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAttention {
    NeedsInput,
    Working,
    Unread,
}

/// `resolveSessionAttention`: needs input > working > unread. Unread only
/// applies when the turn has settled and the session is not the visible one.
pub fn resolve_session_attention(
    pending_input: &PendingInput,
    is_streaming: bool,
    unseen_count: u32,
    is_active: bool,
) -> Option<SessionAttention> {
    if matches!(pending_input, PendingInput::Waiting(p) if p.count > 0) {
        return Some(SessionAttention::NeedsInput);
    }
    if is_streaming {
        return Some(SessionAttention::Working);
    }
    (!is_active && unseen_count > 0).then_some(SessionAttention::Unread)
}

// ---------------------------------------------------------------------------
// Per-window badge aggregation (`dock-badge.mjs`)
// ---------------------------------------------------------------------------

const UNKNOWN_ORIGIN: &str = "__unknown__";

/// Each window reports its own count. Windows on the same origin report the
/// same number, so the total takes the max per origin and sums across
/// distinct origins; a window with 0 cannot hide another's count, and
/// removing a window cannot clear the badge globally.
#[derive(Debug, Default)]
pub struct BadgeAggregator {
    by_sender: HashMap<String, (String, u32)>,
}

/// `originOfUrl`: `scheme://host[:port]`, or the trimmed input when it does
/// not parse, or `__unknown__` when blank.
pub fn origin_of_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return UNKNOWN_ORIGIN.to_owned();
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_owned();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if scheme.is_empty() || authority.is_empty() {
        return trimmed.to_owned();
    }
    format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority
            .rsplit('@')
            .next()
            .unwrap_or(authority)
            .to_ascii_lowercase()
    )
}

/// Clamp a reported count: JS `Math.max(0, Math.floor(x))` with non-finite as 0.
pub fn normalize_count(value: f64) -> u32 {
    if value.is_finite() {
        value.floor().clamp(0.0, f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

impl BadgeAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `sender`'s count. Blank sender ids are ignored (returns 0, like
    /// the JS guard). Returns the new total.
    pub fn set(&mut self, sender: &str, origin: &str, count: f64) -> u32 {
        if sender.is_empty() {
            return 0;
        }
        let origin = match origin.trim() {
            "" => UNKNOWN_ORIGIN.to_owned(),
            o => o.to_owned(),
        };
        self.by_sender
            .insert(sender.to_owned(), (origin, normalize_count(count)));
        self.total()
    }

    pub fn remove(&mut self, sender: &str) -> u32 {
        self.by_sender.remove(sender);
        self.total()
    }

    pub fn total(&self) -> u32 {
        let mut max_by_origin: HashMap<&str, u32> = HashMap::new();
        for (origin, count) in self.by_sender.values() {
            let slot = max_by_origin.entry(origin.as_str()).or_insert(0);
            *slot = (*slot).max(*count);
        }
        max_by_origin
            .values()
            .fold(0u32, |a, b| a.saturating_add(*b))
    }

    pub fn len(&self) -> usize {
        self.by_sender.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_sender.is_empty()
    }

    pub fn clear(&mut self) {
        self.by_sender.clear();
    }
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

/// At most this many session rows show inline; the rest go under `N more…`.
pub const MAX_TRAY_SESSIONS: usize = 8;
pub const MAX_TRAY_APPROVALS: usize = 10;
const MAX_SESSION_LABEL: usize = 40;
const MAX_SUBTITLE: usize = 48;
const MAX_APPROVAL_SESSION: usize = 24;
const MAX_APPROVAL_LABEL: usize = 34;

/// Session status as the tray renders it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayStatus {
    #[default]
    Idle,
    Busy,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TraySession {
    pub id: String,
    pub title: String,
    pub status: TrayStatus,
    /// Unread turn results (unseen notifications).
    pub unseen: u32,
    pub has_error: bool,
    pub subtitle: Option<String>,
    pub directory: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalKind {
    Permission,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayApproval {
    pub id: String,
    pub kind: ApprovalKind,
    pub session_id: String,
    pub session_title: String,
    pub label: String,
    pub directory: String,
}

/// Everything the tray shows (`desktop_tray_update`'s menu snapshot).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TraySnapshot {
    pub instance_name: String,
    pub sessions: Vec<TraySession>,
    pub approvals: Vec<TrayApproval>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrayCounts {
    pub busy: u32,
    pub error: u32,
    pub approvals: u32,
    pub unseen: u32,
}

/// Which tray icon variant to show: busy work breathes, unread (with nothing
/// active) holds a filled icon, otherwise the plain outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayIconState {
    Idle,
    Unseen,
    Busy,
}

/// Which status icon a session row takes. `Blank` keeps the gutter aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowIcon {
    Busy,
    Retry,
    Error,
    Unseen,
    Blank,
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub fn tray_counts(snapshot: &TraySnapshot) -> TrayCounts {
    TrayCounts {
        busy: count_u32(
            snapshot
                .sessions
                .iter()
                .filter(|s| matches!(s.status, TrayStatus::Busy | TrayStatus::Retry))
                .count(),
        ),
        error: count_u32(snapshot.sessions.iter().filter(|s| s.has_error).count()),
        approvals: count_u32(snapshot.approvals.len()),
        unseen: snapshot
            .sessions
            .iter()
            .fold(0u32, |sum, s| sum.saturating_add(s.unseen)),
    }
}

/// Text next to the icon, reserved for the two states where a precise count
/// is actionable: pending approvals and errors. Geometric Shapes glyphs so
/// macOS renders them monochrome.
pub fn tray_title(counts: &TrayCounts) -> String {
    if counts.approvals > 0 {
        format!("◆ {}", counts.approvals)
    } else if counts.error > 0 {
        format!("▲ {}", counts.error)
    } else {
        String::new()
    }
}

pub fn tray_icon_state(counts: &TrayCounts) -> TrayIconState {
    if counts.busy > 0 {
        TrayIconState::Busy
    } else if counts.unseen > 0 {
        TrayIconState::Unseen
    } else {
        TrayIconState::Idle
    }
}

pub fn tray_tooltip(counts: &TrayCounts, session_count: usize) -> String {
    if session_count == 0 {
        return "PiChamber — no active sessions".to_owned();
    }
    let mut bits = Vec::new();
    if counts.approvals > 0 {
        bits.push(format!("{} awaiting approval", counts.approvals));
    }
    if counts.error > 0 {
        bits.push(format!("{} with errors", counts.error));
    }
    if counts.busy > 0 {
        bits.push(format!("{} working", counts.busy));
    }
    if counts.unseen > 0 {
        bits.push(format!("{} unread", counts.unseen));
    }
    let suffix = if bits.is_empty() {
        " · idle".to_owned()
    } else {
        format!(" · {}", bits.join(", "))
    };
    let plural = if session_count == 1 { "" } else { "s" };
    format!("PiChamber — {session_count} session{plural}{suffix}")
}

/// `truncate(value, max)`: trim, then cut to `max` UTF-16 units with a
/// trailing `…`. Counted in `char`s here (the difference only shows for
/// astral characters, which are not cut mid-pair).
pub fn truncate(value: &str, max: usize) -> String {
    let text = value.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

pub fn row_icon(session: &TraySession) -> RowIcon {
    match session.status {
        TrayStatus::Busy => RowIcon::Busy,
        TrayStatus::Retry => RowIcon::Retry,
        TrayStatus::Idle if session.has_error => RowIcon::Error,
        TrayStatus::Idle if session.unseen > 0 => RowIcon::Unseen,
        TrayStatus::Idle => RowIcon::Blank,
    }
}

pub fn session_label(session: &TraySession) -> String {
    let title = if session.title.trim().is_empty() {
        "Untitled session"
    } else {
        session.title.as_str()
    };
    truncate(title, MAX_SESSION_LABEL)
}

pub fn session_sublabel(session: &TraySession) -> Option<String> {
    session
        .subtitle
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| truncate(s, MAX_SUBTITLE))
}

pub fn approval_label(approval: &TrayApproval) -> String {
    let (icon, fallback) = match approval.kind {
        ApprovalKind::Permission => ("⛔", "Permission request"),
        ApprovalKind::Question => ("❓", "Question"),
    };
    let who = match approval.session_title.trim() {
        "" => "Session".to_owned(),
        t => truncate(t, MAX_APPROVAL_SESSION),
    };
    let what = match approval.label.trim() {
        "" => fallback.to_owned(),
        l => truncate(l, MAX_APPROVAL_LABEL),
    };
    format!("{icon} {who} — {what}")
}

/// Header line of the menu: the instance name, else `PiChamber`.
pub fn tray_header(snapshot: &TraySnapshot) -> &str {
    match snapshot.instance_name.trim() {
        "" => "PiChamber",
        name => name,
    }
}

/// Split a list into the inline rows and the `N more…` overflow.
pub fn split_overflow<T>(items: &[T], max: usize) -> (&[T], &[T]) {
    items.split_at(items.len().min(max))
}

/// Label of the overflow submenu.
pub fn more_label(count: usize) -> String {
    format!("{count} more…")
}

/// A menu rebuild is only needed when this changes (`menuKey`); title,
/// tooltip and icon are compared separately. The key covers exactly the
/// fields the menu renders.
pub fn menu_key(snapshot: &TraySnapshot) -> String {
    let mut key = String::new();
    key.push_str(&snapshot.instance_name);
    for s in &snapshot.sessions {
        key.push_str(&format!(
            "\u{1}{}|{}|{:?}|{}|{}|{}|{}",
            s.id,
            s.title,
            s.status,
            s.unseen,
            s.has_error,
            s.subtitle.as_deref().unwrap_or(""),
            s.directory
        ));
    }
    for a in &snapshot.approvals {
        key.push_str(&format!(
            "\u{2}{}|{:?}|{}|{}|{}|{}",
            a.id, a.kind, a.session_id, a.session_title, a.label, a.directory
        ));
    }
    key
}

/// Computed tray presentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    pub title: String,
    pub tooltip: String,
    pub icon: TrayIconState,
    pub counts: TrayCounts,
}

pub fn tray_view(snapshot: &TraySnapshot) -> TrayView {
    let counts = tray_counts(snapshot);
    TrayView {
        title: tray_title(&counts),
        tooltip: tray_tooltip(&counts, snapshot.sessions.len()),
        icon: tray_icon_state(&counts),
        counts,
    }
}

#[cfg(test)]
mod tests;
