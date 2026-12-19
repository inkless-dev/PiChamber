//! Who is working: `assistantWorkingState.ts` and the session presentation
//! inputs `ChatContainer.tsx` derives.

use crate::entry::Entry;

/// Transport state of the session's server (`connection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Connection {
    Loading,
    #[default]
    Ready,
    Unavailable,
    Error,
}

/// Whether retained state is verified (`transportUncertain` is the native
/// resume probe: ready, but not yet confirmed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    Verified,
    Uncertain,
}

/// `resolveSessionWorkingPresentation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionWorking {
    Idle,
    /// Verified live work.
    Working,
    /// Last seen working while the transport is unverified: shown as
    /// reconnecting, never as live work or a finished turn.
    AwaitingRecovery,
}

/// Inputs of [`session_working`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkingInputs {
    pub connection: Connection,
    pub transport: Transport,
    /// Busy without a running extension command, or retrying.
    pub authoritative_working: bool,
    /// The last message is an unfinished assistant.
    pub pending_assistant: bool,
    /// The reducer still names a streaming message.
    pub retained_stream: bool,
}

pub fn session_working(inputs: WorkingInputs) -> SessionWorking {
    let verified =
        inputs.connection == Connection::Ready && inputs.transport == Transport::Verified;
    let last_observed = inputs.authoritative_working || inputs.pending_assistant;
    if verified && last_observed {
        SessionWorking::Working
    } else if !verified && (last_observed || inputs.retained_stream) {
        SessionWorking::AwaitingRecovery
    } else {
        SessionWorking::Idle
    }
}

/// `isSessionAssistantWorking`.
pub fn is_session_assistant_working(
    connection: Connection,
    authoritative_working: bool,
    pending_assistant: bool,
) -> bool {
    connection == Connection::Ready && (authoritative_working || pending_assistant)
}

/// `resolveTurnStreamingAssistantId`: the live id when it belongs to the
/// turn, else the last incomplete assistant.
pub fn turn_streaming_assistant<'e>(
    active: Option<&str>,
    assistants: impl DoubleEndedIterator<Item = (&'e str, bool)> + Clone,
) -> Option<&'e str> {
    if let Some(active) = active
        && let Some((id, _)) = assistants.clone().find(|(id, _)| *id == active)
    {
        return Some(id);
    }
    assistants
        .rev()
        .find(|(_, completed)| !completed)
        .map(|(id, _)| id)
}

/// `resolveTurnStreamingAssistantId` over entries.
pub fn turn_streaming_entry<'a>(
    active: Option<&str>,
    assistants: &'a [Entry<'a>],
) -> Option<&'a str> {
    turn_streaming_assistant(
        active,
        assistants.iter().map(|e| (e.id.as_ref(), e.is_completed())),
    )
}

/// Inputs of [`should_show_turn_working_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnWorkingInputs<'s> {
    pub is_last_turn: bool,
    pub session_working: bool,
    pub turn_in_active_stream: bool,
    pub active_streaming_id: Option<&'s str>,
    pub steering: bool,
    /// A plain prompt still waits for the server's echo.
    pub awaiting_prompt_echo: bool,
}

/// `shouldShowTurnWorkingStatus`.
pub fn should_show_turn_working_status(i: TurnWorkingInputs<'_>) -> bool {
    i.turn_in_active_stream
        || (i.is_last_turn
            && i.session_working
            && !i.awaiting_prompt_echo
            && (i.steering || i.active_streaming_id.is_none()))
}

/// `isTurnAssistantWorking`.
pub fn is_turn_assistant_working(
    message_id: &str,
    active_streaming_id: Option<&str>,
    retrying: bool,
    awaiting_recovery: bool,
) -> bool {
    retrying || awaiting_recovery || active_streaming_id == Some(message_id)
}
