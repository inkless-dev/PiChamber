//! Stream reducers: port of `reducers/streamReducers.ts`, the stream half of
//! `reducers/reducerHelpers.ts` and `markHydratedLiveActivity` from
//! `reducers/sessionProjection.ts`.
//!
//! Functions mutate one [`Transcript`] in place and record what they touched
//! through its `mark_*` helpers. Deliberate differences from TypeScript are
//! marked `NOTE(diff)` and listed in the README.

use pc_protocol::model::{MessagePart, RetryInfo};
use pc_protocol::payloads::{MessageEndPayload, MessageStartPayload};
use pc_protocol::{MessageRole, ToolState};

use crate::model::{
    FileRef, Lifecycle, Message, MessageError, Ms, Part, PartBody, PartKind, Role, StreamText,
    TextChange, ToolCall,
};
use crate::transcript::Transcript;

pub(crate) use crate::tools::{ToolPhase, reduce_tool};

/// `USER_MESSAGE_RECONCILE_WINDOW_MS`.
pub const USER_RECONCILE_WINDOW_MS: Ms = 250.0;

/// `isSyntheticUserMessageId`: the daemon's live id for a user message.
pub fn is_synthetic_user_id(message_id: &str, session_id: &str) -> bool {
    message_id
        .strip_prefix("user-")
        .and_then(|rest| rest.strip_prefix(session_id))
        .is_some_and(|rest| rest.starts_with('-'))
}

/// `findReusablePersistedUser`: the hydrated user a synthetic live user id
/// stands for (same text, created within 250 ms, closest wins).
pub(crate) fn find_reusable_persisted_user(
    t: &Transcript,
    text: &str,
    created_at: Ms,
) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    let mut best: Option<(usize, Ms)> = None;
    for (position, m) in t.messages.iter().enumerate() {
        if m.role != Role::User || m.text != text || is_synthetic_user_id(&m.id, &t.session_id) {
            continue;
        }
        let distance = (m.created_at - created_at).abs();
        if distance <= USER_RECONCILE_WINDOW_MS && best.is_none_or(|(_, d)| distance < d) {
            best = Some((position, distance));
        }
    }
    best.map(|(position, _)| position)
}

/// `resolveParentId`.
pub(crate) fn resolve_parent_id(t: &Transcript, parent: Option<&str>) -> Option<String> {
    let parent = parent?;
    if let Some(id) = t.canonical_id(parent) {
        return Some(id.to_owned());
    }
    if is_synthetic_user_id(parent, &t.session_id)
        && let Some(user) = t.last_user()
    {
        return Some(user.id.clone());
    }
    Some(parent.to_owned())
}

/// `resolveAssistantMessage`: the assistant an id addresses, adopting a
/// synthetic live id onto the open (or trailing) hydrated assistant.
pub(crate) fn resolve_assistant(t: &mut Transcript, message_id: &str) -> Option<usize> {
    if let Some(position) = t.position(message_id)
        && t.messages[position].role == Role::Assistant
    {
        return Some(position);
    }
    let open = t
        .messages
        .iter()
        .rposition(|m| m.role == Role::Assistant && (m.streaming || m.duration_ms.is_none()));
    let trailing = t
        .messages
        .len()
        .checked_sub(1)
        .filter(|&i| t.messages[i].role == Role::Assistant);
    let position = open.or(trailing)?;
    let canonical = t.messages[position].id.clone();
    t.alias(message_id, &canonical);
    Some(position)
}

/// `ensureMessage` for `assistant.message.start`. Returns the position.
pub(crate) fn ensure_message(t: &mut Transcript, payload: &MessageStartPayload) -> usize {
    if let Some(position) = t.position(&payload.message_id) {
        adopt_files(t, position, payload);
        return position;
    }
    let role = match payload.role {
        MessageRole::User => Role::User,
        _ => Role::Assistant,
    };
    let text = payload.text.as_deref().unwrap_or("");
    if role == Role::User
        && is_synthetic_user_id(&payload.message_id, &t.session_id)
        && let Some(position) = find_reusable_persisted_user(t, text, payload.started_at)
    {
        let canonical = t.messages[position].id.clone();
        t.alias(&payload.message_id, &canonical);
        adopt_files(t, position, payload);
        return position;
    }
    let mut message = Message::new(payload.message_id.clone(), role, payload.started_at);
    message.parent_id = resolve_parent_id(t, payload.parent_id.as_deref());
    if role == Role::User {
        message.text = text.to_owned();
    }
    message.streaming = role == Role::Assistant;
    message.model = payload.model.clone();
    message.thinking_level = payload.thinking_level.clone();
    if role == Role::User {
        message.parts.extend(file_parts(payload));
    }
    t.insert_message(message)
}

/// A user message start's `file` parts.
fn file_parts(payload: &MessageStartPayload) -> impl Iterator<Item = Part> + '_ {
    payload
        .files
        .iter()
        .flatten()
        .filter_map(|file| match file {
            MessagePart::File(file) => Some(Part {
                id: file.id.clone(),
                aliases: Vec::new(),
                index: file.index,
                streaming: false,
                body: PartBody::File(FileRef {
                    mime: file.mime.clone(),
                    filename: file.filename.clone(),
                    url: file.url.clone(),
                }),
            }),
            _ => None,
        })
}

/// NOTE(diff): the server's echo of a sent user message lands on the optimistic row, which
/// TypeScript returns untouched; that row has no files (native's optimistic rows carry only
/// text), so the echo's files fill them in. A row that already has files keeps them.
fn adopt_files(t: &mut Transcript, position: usize, payload: &MessageStartPayload) {
    let message = &mut t.messages[position];
    if message.role != Role::User || message.parts.iter().any(|p| p.kind() == PartKind::File) {
        return;
    }
    let before = message.parts.len();
    message.parts.extend(file_parts(payload));
    if message.parts.len() != before {
        t.mark_structure(position);
    }
}

/// `settleThinkingParts`.
pub(crate) fn settle_thinking(t: &mut Transcript, position: usize) {
    let mut changed = false;
    for part in &mut t.messages[position].parts {
        if part.streaming && part.kind() == PartKind::Thinking {
            part.streaming = false;
            changed = true;
        }
    }
    if changed {
        t.mark_structure(position);
    }
}

pub(crate) fn set_message_streaming(t: &mut Transcript, position: usize, streaming: bool) {
    if t.messages[position].streaming != streaming {
        t.messages[position].streaming = streaming;
        t.mark_structure(position);
    }
}

fn record_text_change(t: &mut Transcript, position: usize, change: TextChange) {
    match change {
        TextChange::Unchanged => {}
        TextChange::Appended => t.mark_text(position),
        TextChange::Rewritten => t.mark_structure(position),
    }
}

/// `reduceAssistantDelta`. Returns true when the delta landed.
pub(crate) fn reduce_delta(
    t: &mut Transcript,
    kind: PartKind,
    message_id: &str,
    part_id: Option<&str>,
    content_index: u32,
    delta: &str,
) -> bool {
    let Some(position) = resolve_assistant(t, message_id) else {
        return false;
    };
    set_message_streaming(t, position, true);
    let canonical = t.messages[position].id.clone();
    t.add_streaming(&canonical);
    if kind == PartKind::Text {
        settle_thinking(t, position);
    }
    let wire = kind.wire();
    let part_id = part_id.map_or_else(|| format!("{canonical}:{wire}"), str::to_owned);
    let parts = &t.messages[position].parts;
    let existing = parts
        .iter()
        .position(|p| p.matches_id(&part_id))
        .or_else(|| {
            let candidates = [
                format!("{canonical}:{wire}:{content_index}"),
                format!("{canonical}:{content_index}"),
                format!("{canonical}:{wire}"),
            ];
            candidates
                .iter()
                .find_map(|c| {
                    parts
                        .iter()
                        .position(|p| p.matches_id(c) && p.kind() == kind)
                })
                .or_else(|| {
                    parts
                        .iter()
                        .position(|p| p.kind() == kind && p.index == content_index)
                })
        });
    if let Some(index) = existing {
        let part = &mut t.messages[position].parts[index];
        if part.kind() != kind {
            return false;
        }
        let flipped = !part.streaming;
        part.streaming = true;
        if !part.matches_id(&part_id) {
            part.aliases.push(part_id);
        }
        let change = part
            .text_mut()
            .map_or(TextChange::Unchanged, |text| text.push_delta(delta));
        record_text_change(t, position, change);
        if flipped {
            t.mark_structure(position);
        }
        return true;
    }
    let message = &mut t.messages[position];
    let text = StreamText::new(delta);
    message.parts.push(Part {
        id: part_id,
        aliases: Vec::new(),
        index: message.parts.len() as u32,
        streaming: true,
        body: if kind == PartKind::Text {
            PartBody::Text(text)
        } else {
            PartBody::Thinking(text)
        },
    });
    t.mark_structure(position);
    true
}

fn assembled(message: &Message, kind: PartKind) -> String {
    message
        .parts
        .iter()
        .filter(|p| p.kind() == kind)
        .filter_map(|p| p.text())
        .map(StreamText::as_str)
        .collect()
}

/// `finalizeAssembledParts`: the canonical text lands on the first part of
/// its kind; extra parts of that kind are emptied.
fn finalize_parts(t: &mut Transcript, position: usize, kind: PartKind, canonical: &str) {
    let message = &mut t.messages[position];
    let mut first = true;
    let mut found = false;
    let mut structural = false;
    let mut appended = false;
    for part in message.parts.iter_mut().filter(|p| p.kind() == kind) {
        found = true;
        let value = if first { canonical } else { "" };
        first = false;
        if part.streaming {
            part.streaming = false;
            structural = true;
        }
        match part.text_mut().map(|text| text.set(value)) {
            Some(TextChange::Rewritten) => structural = true,
            Some(TextChange::Appended) => appended = true,
            _ => {}
        }
    }
    if !found && !canonical.is_empty() {
        let id = format!("{}:{}", message.id, kind.wire());
        let text = StreamText::new(canonical);
        message.parts.push(Part {
            id,
            aliases: Vec::new(),
            index: message.parts.len() as u32,
            streaming: false,
            body: if kind == PartKind::Text {
                PartBody::Text(text)
            } else {
                PartBody::Thinking(text)
            },
        });
        structural = true;
    }
    if structural {
        t.mark_structure(position);
    } else if appended {
        t.mark_text(position);
    }
}

/// `reduceMessageEnd`.
pub(crate) fn reduce_message_end(t: &mut Transcript, payload: &MessageEndPayload, now: Ms) {
    let Some(position) = resolve_assistant(t, &payload.message_id) else {
        return;
    };
    let message = &t.messages[position];
    let text = payload
        .text
        .clone()
        .unwrap_or_else(|| assembled(message, PartKind::Text));
    let thinking = payload
        .thinking
        .clone()
        .unwrap_or_else(|| assembled(message, PartKind::Thinking));
    finalize_parts(t, position, PartKind::Text, &text);
    finalize_parts(t, position, PartKind::Thinking, &thinking);
    let continuing = payload.continuing == Some(true) && payload.error.is_none();
    let message = &mut t.messages[position];
    message.text = text;
    message.thinking = thinking;
    message.streaming = continuing;
    if let Some(duration) = payload.duration_ms {
        message.duration_ms = Some(duration);
    } else if message.created_at > 0.0 {
        message.duration_ms = Some((now - message.created_at).max(100.0));
    }
    if let Some(level) = &payload.thinking_level {
        message.thinking_level = Some(level.clone());
    }
    if let Some(error) = &payload.error {
        message.error = Some(MessageError {
            code: error.code.as_str().to_owned(),
            message: error.message.clone(),
        });
    }
    if let Some(usage) = payload.usage {
        message.usage = Some(usage);
    }
    let canonical = message.id.clone();
    if continuing {
        t.add_streaming(&canonical);
    } else if payload.error.is_none() {
        t.remove_streaming(&canonical);
    }
    t.mark_structure(position);
}

/// Clear stream ownership and every streaming flag.
///
/// NOTE(diff): TypeScript clears only message flags; parts keep
/// `streaming: true` after a terminal lifecycle. Settling parts too keeps a
/// pacer from treating a dead part as live.
pub(crate) fn settle_all(t: &mut Transcript) {
    t.streaming.clear();
    for position in 0..t.messages.len() {
        let message = &mut t.messages[position];
        let mut changed = std::mem::replace(&mut message.streaming, false);
        for part in &mut message.parts {
            changed |= std::mem::replace(&mut part.streaming, false);
        }
        if changed {
            t.mark_structure(position);
        }
    }
}

fn set_lifecycle(t: &mut Transcript, lifecycle: Lifecycle) {
    if t.lifecycle != lifecycle {
        t.lifecycle = lifecycle;
        t.mark_meta();
    }
}

/// `reduceLifecycle`.
pub(crate) fn reduce_lifecycle(t: &mut Transcript, state: &Lifecycle) {
    match state {
        Lifecycle::Retry(info) => set_lifecycle(t, Lifecycle::Retry(info.clone())),
        // Pi's preparatory busy frame keeps the retry notice.
        Lifecycle::Busy { command: None } if matches!(t.lifecycle, Lifecycle::Retry(_)) => {}
        Lifecycle::Busy { .. } => set_lifecycle(t, state.clone()),
        terminal => {
            set_lifecycle(t, terminal.clone());
            settle_all(t);
        }
    }
}

/// `assistant.message.start`.
pub(crate) fn reduce_message_start(t: &mut Transcript, payload: &MessageStartPayload) {
    // A message start is live-turn evidence; during a retry it only means the
    // request started, so the retry notice stays until output arrives.
    if !matches!(t.lifecycle, Lifecycle::Retry(_)) {
        set_lifecycle(t, Lifecycle::BUSY);
    }
    let position = ensure_message(t, payload);
    if payload.role == MessageRole::Assistant {
        let id = t.messages[position].id.clone();
        t.add_streaming(&id);
    }
}

/// Text, thinking or tool output proves the turn streams: busy, no retry.
pub(crate) fn mark_output(t: &mut Transcript) {
    set_lifecycle(t, Lifecycle::BUSY);
}

/// `reduceInterrupted`.
pub(crate) fn reduce_interrupted(t: &mut Transcript, streaming: bool) {
    set_lifecycle(t, Lifecycle::Interrupted);
    if !streaming {
        return;
    }
    for id in std::mem::take(&mut t.streaming) {
        if let Some(position) = t.position(&id) {
            let message = &mut t.messages[position];
            message.streaming = false;
            message.error = Some(MessageError {
                code: "SESSION_INTERRUPTED".into(),
                message: None,
            });
            t.mark_structure(position);
        }
    }
}

/// `reduceError`: one terminal error across a multi-message turn, running
/// tools end as errors.
///
/// NOTE(diff): TypeScript clears `error` on every non-terminal streaming
/// message. After automatic retries those are the failed attempts, whose own
/// `assistant.message.end` errors the server keeps (see the recorded `error`
/// fixture); this port keeps an error a message already has.
pub(crate) fn reduce_error(t: &mut Transcript, code: &str, text: Option<&str>, now: Ms) {
    set_lifecycle(t, Lifecycle::Error);
    let mut positions: Vec<usize> = t.streaming.iter().filter_map(|id| t.position(id)).collect();
    positions.sort_unstable();
    positions.dedup();
    let terminal = positions.iter().copied().reduce(|latest, p| {
        if t.messages[p].created_at >= t.messages[latest].created_at {
            p
        } else {
            latest
        }
    });
    for position in positions {
        let message = &mut t.messages[position];
        message.streaming = false;
        if Some(position) == terminal {
            message.error = Some(MessageError {
                code: code.to_owned(),
                message: text.map(str::to_owned),
            });
        }
        if message.duration_ms.is_none() && message.created_at > 0.0 {
            message.duration_ms = Some((now - message.created_at).max(100.0));
        }
        for part in &mut message.parts {
            let running = part.tool().is_some_and(ToolCall::is_running);
            if !part.streaming && !running {
                continue;
            }
            part.streaming = false;
            if let PartBody::Tool(tool) = &mut part.body
                && running
            {
                tool.state = ToolState::Error;
                if let Some(text) = text {
                    tool.error = Some(text.to_owned());
                }
                tool.ended_at = tool.ended_at.or(Some(now));
            }
        }
        t.mark_structure(position);
    }
    t.streaming.clear();
}

/// Options for [`mark_hydrated_live_activity`].
#[derive(Debug, Clone, Default)]
pub(crate) struct LiveActivity<'a> {
    pub is_streaming: Option<bool>,
    pub lifecycle: Option<&'a Lifecycle>,
    pub infer_from_running_tools: bool,
    pub settle_when_idle: bool,
}

/// `markHydratedLiveActivity`: restore live ownership from a detail or
/// snapshot that reports a running turn, or settle one that does not.
pub(crate) fn mark_hydrated_live_activity(t: &mut Transcript, o: LiveActivity<'_>) {
    if let Some(Lifecycle::Busy {
        command: Some(command),
    }) = o.lifecycle
        && o.is_streaming != Some(true)
    {
        set_lifecycle(
            t,
            Lifecycle::Busy {
                command: Some(command.clone()),
            },
        );
        if o.settle_when_idle {
            settle_all(t);
        }
        return;
    }
    let mut running: Vec<(usize, usize)> = Vec::new();
    let mut running_messages: Vec<String> = Vec::new();
    for (mi, message) in t.messages.iter().enumerate() {
        for (pi, part) in message.parts.iter().enumerate() {
            if let Some(tool) = part.tool().filter(|tool| tool.is_running()) {
                running.push((mi, pi));
                if let Some(owner) = t.tools_by_call_id.get(&tool.tool_call_id) {
                    running_messages.push(owner.clone());
                }
            }
        }
    }
    let live = o.is_streaming == Some(true)
        || o.lifecycle.is_some_and(Lifecycle::is_active)
        || (o.infer_from_running_tools && !running_messages.is_empty());
    if !live {
        if let Lifecycle::Retry(_) = t.lifecycle {
            set_lifecycle(t, Lifecycle::Idle);
        }
        if o.settle_when_idle {
            settle_all(t);
        }
        return;
    }
    let lifecycle = match o.lifecycle {
        Some(Lifecycle::Retry(info)) => Lifecycle::Retry(info.clone()),
        _ => Lifecycle::BUSY,
    };
    set_lifecycle(t, lifecycle);
    for (mi, pi) in running {
        if !t.messages[mi].parts[pi].streaming {
            t.messages[mi].parts[pi].streaming = true;
            t.mark_structure(mi);
        }
    }
    let target = running_messages
        .last()
        .and_then(|id| t.position(id))
        .or_else(|| t.messages.iter().rposition(|m| m.role == Role::Assistant));
    if let Some(position) = target.filter(|&p| t.messages[p].role == Role::Assistant) {
        set_message_streaming(t, position, true);
        let id = t.messages[position].id.clone();
        t.add_streaming(&id);
    }
}

/// Lifecycle from a wire state plus its retry and command fields.
pub(crate) fn wire_lifecycle(
    state: &pc_protocol::LifecycleState,
    retry: Option<&RetryInfo>,
    command: Option<&str>,
) -> Lifecycle {
    Lifecycle::from_wire(state, retry, command)
}
