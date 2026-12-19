//! Hydration: `hydrateSessionFromDetail` (`reducers/sessionProjection.ts`),
//! `mergeHydratedSession` (`sync/pi-session-store-helpers.ts`) and the
//! older-page merge in `PiSessionStore.loadOlderMessages`.

use pc_protocol::model::{Message as WireMessage, MessagePart, MessageView, Session};
use pc_protocol::rest::{SessionDetailResponse, SessionMessagesResponse};

use crate::events::apply_live_extras;
use crate::model::{
    ExtensionInfo, FileRef, Message, MessageError, Ms, Part, PartBody, Role, StreamText, ToolCall,
    to_client_timestamp,
};
use crate::reducer::{self, LiveActivity, find_reusable_persisted_user, is_synthetic_user_id};
use crate::transcript::{OlderPages, ReadOnly, Transcript};

fn older_pages(has_more: bool, cursor: Option<&String>) -> OlderPages {
    match cursor {
        Some(cursor) if has_more => OlderPages::More {
            cursor: cursor.clone(),
        },
        _ => OlderPages::Complete,
    }
}

fn convert_part(part: &MessagePart, server_now: Option<Ms>, now: Ms) -> Option<Part> {
    let (id, index, body) = match part {
        MessagePart::Text(p) => (
            &p.id,
            p.index,
            PartBody::Text(StreamText::new(p.text.clone())),
        ),
        MessagePart::Thinking(p) => (
            &p.id,
            p.index,
            PartBody::Thinking(StreamText::new(p.text.clone())),
        ),
        MessagePart::Tool(p) => (
            &p.id,
            p.index,
            PartBody::Tool(Box::new(ToolCall {
                tool_call_id: p.tool_call_id.clone(),
                name: p.name.clone(),
                input: p.input.clone(),
                output: p.output.clone(),
                render: p.render.clone(),
                error: p.error.clone(),
                metadata: p.metadata.clone(),
                is_error: p.is_error,
                state: p.state.clone(),
                started_at: to_client_timestamp(p.started_at, server_now, now),
                ended_at: to_client_timestamp(p.ended_at, server_now, now),
            })),
        ),
        MessagePart::Attachment(p) => (&p.id, p.index, PartBody::Attachment(p.attachment.clone())),
        MessagePart::File(p) => (
            &p.id,
            p.index,
            PartBody::File(FileRef {
                mime: p.mime.clone(),
                filename: p.filename.clone(),
                url: p.url.clone(),
            }),
        ),
        MessagePart::Unknown => return None,
    };
    Some(Part {
        id: id.clone(),
        aliases: Vec::new(),
        index,
        streaming: false,
        body,
    })
}

/// Convert one projected message. Unknown roles are skipped.
pub(crate) fn convert_message(
    view: &MessageView,
    server_now: Option<Ms>,
    now: Ms,
) -> Option<Message> {
    let mut message = match &view.message {
        WireMessage::User(m) => {
            let mut message = Message::new(m.id.clone(), Role::User, m.created_at);
            message.parent_id.clone_from(&m.parent_id);
            message.text.clone_from(&m.text);
            message
        }
        WireMessage::Assistant(m) => {
            let mut message = Message::new(m.id.clone(), Role::Assistant, m.created_at);
            message.parent_id.clone_from(&m.parent_id);
            message.text.clone_from(&m.text);
            message.thinking.clone_from(&m.thinking);
            message.duration_ms = m.duration_ms;
            message.error = m.error.as_ref().map(|e| MessageError {
                code: e.code.as_str().to_owned(),
                message: e.message.clone(),
            });
            message.model.clone_from(&m.model);
            message.thinking_level.clone_from(&m.thinking_level);
            message.usage = m.usage;
            message
        }
        WireMessage::Extension(m) => {
            let mut message = Message::new(m.id.clone(), Role::Extension, m.created_at);
            message.parent_id.clone_from(&m.parent_id);
            message.text = m.text.clone().unwrap_or_default();
            message.extension = Some(ExtensionInfo {
                custom_type: m.custom_type.clone(),
                data: m.data.clone(),
                details: m.details.clone(),
                render: m.render.clone(),
            });
            message
        }
        WireMessage::Unknown => return None,
    };
    message.parts = view
        .parts
        .iter()
        .filter_map(|p| convert_part(p, server_now, now))
        .collect();
    Some(message)
}

fn fill_messages(t: &mut Transcript, views: &[MessageView], server_now: Option<Ms>, now: Ms) {
    for view in views {
        let Some(message) = convert_message(view, server_now, now) else {
            continue;
        };
        for part in &message.parts {
            if let Some(tool) = part.tool() {
                t.tools_by_call_id
                    .insert(tool.tool_call_id.clone(), message.id.clone());
            }
        }
        t.insert_message(message);
    }
}

/// `resolveExistingSessionComposerSelection`: the session's own model and
/// thinking, else the latest assistant turn's.
fn resolve_selection(t: &mut Transcript, session: &Session) {
    let last = t
        .messages
        .iter()
        .filter(|m| m.role == Role::Assistant && (m.model.is_some() || m.thinking_level.is_some()))
        .reduce(|latest, m| {
            if m.created_at >= latest.created_at {
                m
            } else {
                latest
            }
        });
    t.model = session
        .model
        .clone()
        .or_else(|| last.and_then(|m| m.model.clone()));
    t.thinking = session
        .thinking
        .clone()
        .or_else(|| last.and_then(|m| m.thinking_level.clone()));
}

/// `hydrateSessionFromDetail`.
pub fn transcript_from_detail(detail: &SessionDetailResponse, now: Ms) -> Transcript {
    let mut t = Transcript::new(detail.session.id.clone(), detail.session.directory.clone());
    t.last_sequence = detail.last_sequence;
    if detail.read_only == Some(true) {
        t.read_only = Some(ReadOnly {
            reason: detail.read_only_reason.clone(),
        });
    }
    t.older = older_pages(
        detail.has_more_before == Some(true),
        detail.before_cursor.as_ref(),
    );
    apply_live_extras(&mut t, &detail.extras);
    fill_messages(&mut t, &detail.messages, detail.server_now, now);
    resolve_selection(&mut t, &detail.session);
    t.extension_model_sequence = detail.session.extension_model_sequence;
    t.compaction.clone_from(&detail.compaction);
    let lifecycle = reducer::wire_lifecycle(
        &detail.lifecycle,
        detail.retry.as_ref(),
        detail.command.as_deref(),
    );
    reducer::mark_hydrated_live_activity(
        &mut t,
        LiveActivity {
            is_streaming: Some(detail.is_streaming),
            lifecycle: Some(&lifecycle),
            infer_from_running_tools: true,
            settle_when_idle: false,
        },
    );
    t
}

/// `aliasSyntheticUserIfPersisted` + set: overlay one resident message.
fn overlay_message(session: &mut Transcript, message: &Message) {
    if message.role == Role::User
        && is_synthetic_user_id(&message.id, &session.session_id)
        && let Some(position) =
            find_reusable_persisted_user(session, &message.text, message.created_at)
    {
        let canonical = session.messages[position].id.clone();
        session.alias(&message.id, &canonical);
        return;
    }
    session.aliases.remove(&message.id);
    session.insert_message(message.clone());
}

/// Keep the append epoch of parts the view already shows when hydration
/// only extends them, so a pacer does not restart on an unchanged part.
fn inherit_epochs(session: &mut Transcript, existing: &Transcript) {
    for message in &mut session.messages {
        let Some(previous) = existing.message(&message.id) else {
            continue;
        };
        for part in &mut message.parts {
            let Some(before) = previous.part(&part.id).and_then(|p| p.text()) else {
                continue;
            };
            if let Some(text) = part.text_mut() {
                text.inherit(before);
            }
        }
    }
}

/// `mergeHydratedSession`: overlay live or newer resident state onto a
/// fetched copy; a settled fetch at or past the local cursor wins.
pub fn merge_hydrated(
    mut fetched: Transcript,
    existing: &Transcript,
    local_send_pending: bool,
) -> Transcript {
    let fetched_settled = !fetched.lifecycle.is_active()
        && fetched.streaming.is_empty()
        && fetched.last_sequence >= existing.last_sequence
        && !local_send_pending;
    let live_turn = existing.lifecycle.is_active() && !fetched_settled;
    let preserve_existing = live_turn || existing.last_sequence > fetched.last_sequence;
    let preserve_extensions = existing.last_sequence > fetched.last_sequence;
    let preserve_paged =
        matches!(fetched.older, OlderPages::More { .. }) && !existing.messages.is_empty();

    // Local live state no detail carries.
    fetched.ext.notices.clone_from(&existing.ext.notices);
    fetched.ext.errors.clone_from(&existing.ext.errors);
    fetched.ext.catalog_revision = existing.ext.catalog_revision;
    fetched.ext.tree_revision = existing.ext.tree_revision;

    let mut session = fetched;
    if existing.messages.is_empty() && !preserve_existing {
        session.continue_versions(existing);
        session.mark_all();
        return session;
    }
    if preserve_paged {
        session.older = existing.older.clone();
    }
    if preserve_existing {
        session.lifecycle = existing.lifecycle.clone();
        session.streaming.clone_from(&existing.streaming);
    }
    session.last_sequence = session.last_sequence.max(existing.last_sequence);
    if existing.queue.steering > 0 || existing.queue.follow_up > 0 {
        session.queue = existing.queue;
    }
    if existing.model.is_some() && (preserve_existing || session.model.is_none()) {
        session.model.clone_from(&existing.model);
    }
    if existing.thinking.is_some() && (preserve_existing || session.thinking.is_none()) {
        session.thinking.clone_from(&existing.thinking);
    }
    if preserve_extensions {
        let notices = std::mem::take(&mut session.ext.notices);
        let errors = std::mem::take(&mut session.ext.errors);
        session.ext = existing.ext.clone();
        session.ext.notices = notices;
        session.ext.errors = errors;
    }
    if preserve_existing || preserve_paged {
        for message in &existing.messages {
            if preserve_existing || session.position(&message.id).is_none() {
                overlay_message(&mut session, message);
            }
        }
        for (alias, canonical) in &existing.aliases {
            if session.position(canonical).is_some()
                && (preserve_existing || session.position(alias).is_none())
            {
                session.alias(alias, canonical);
            }
        }
        for (call, message) in &existing.tools_by_call_id {
            if preserve_existing || !session.tools_by_call_id.contains_key(call) {
                session
                    .tools_by_call_id
                    .insert(call.clone(), message.clone());
            }
        }
    }
    inherit_epochs(&mut session, existing);
    session.continue_versions(existing);
    session.mark_all();
    session
}

/// Prepend an older page (`?before=`). Resident records win; the page never
/// advances the cursor because it does not cover intervening live events.
pub fn merge_older_page(t: &mut Transcript, page: &SessionMessagesResponse, now: Ms) {
    for view in &page.messages {
        let Some(message) = convert_message(view, page.server_now, now) else {
            continue;
        };
        if t.position(&message.id).is_some() {
            continue;
        }
        for part in &message.parts {
            if let Some(tool) = part.tool() {
                t.tools_by_call_id
                    .entry(tool.tool_call_id.clone())
                    .or_insert_with(|| message.id.clone());
            }
        }
        t.insert_message(message);
    }
    t.older = older_pages(page.has_more_before, page.before_cursor.as_ref());
    t.mark_meta();
}
