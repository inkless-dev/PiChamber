//! Which send applies when the user submits while a session may be busy.
//! Port of the composer decision in `ChatInput.tsx` (`handlePrimaryAction`,
//! `handleQueuedMessageSend`, `canAbort`) and of the queued auto-send in
//! `hooks/useQueuedMessageAutoSend.ts`.
//!
//! - Idle session: a plain prompt.
//! - Busy or retrying, follow-up behaviour `steer`: `steer` now.
//! - Busy or retrying, behaviour `queue`, or an extension command running
//!   (a steer would interrupt the command): hold the message client-side and
//!   send it as a `followUp` when the session is authoritatively idle.
//! - "Send now" on a held message always steers, whatever the session phase;
//!   the daemon decides whether that starts a turn or steers the running one.
//! - A held message that drains at the idle gate is dispatched as `followUp`
//!   so a turn that went busy between gate and arrival follows up instead of
//!   failing `SESSION_BUSY`.

use pc_protocol::SendKind;

use crate::model::Lifecycle;

/// The user's `followUpBehavior` setting. React defaults to `queue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FollowUpBehavior {
    Steer,
    #[default]
    Queue,
}

/// What a composer submit does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendRoute {
    /// Send now with this kind.
    Send(SendKind),
    /// Keep the message in the client-side queue; drain it with
    /// [`queued_drain_kind`] once the session is idle.
    HoldInClientQueue,
}

/// `handlePrimaryAction`, for non-empty text in normal (non-shell) mode.
pub fn route_submit(lifecycle: &Lifecycle, behavior: FollowUpBehavior) -> SendRoute {
    if !lifecycle.is_active() {
        return SendRoute::Send(SendKind::Prompt);
    }
    if behavior == FollowUpBehavior::Queue || lifecycle.running_command().is_some() {
        return SendRoute::HoldInClientQueue;
    }
    SendRoute::Send(SendKind::Steer)
}

/// "Send now" on a held message.
pub fn send_now_kind() -> SendKind {
    SendKind::Steer
}

/// The kind a held message drains with.
pub fn queued_drain_kind() -> SendKind {
    SendKind::FollowUp
}

/// `canAbort`: work is in flight and it is an agent turn, not an extension
/// command.
pub fn can_abort(lifecycle: &Lifecycle) -> bool {
    lifecycle.is_active() && lifecycle.running_command().is_none()
}
