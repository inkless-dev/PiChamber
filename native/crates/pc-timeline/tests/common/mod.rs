//! Shared builders: entries for the pure projection ports, and pc-sync
//! stores/transcripts for the end-to-end cases.
#![allow(dead_code)]

use std::borrow::Cow;

use pc_protocol::rest::SessionDetailResponse;
use pc_protocol::{EventEnvelope, ToolState};
use pc_sync::{Store, ToolCall, Transcript};
use pc_timeline::entry::{Entry, EntryPart, EntryRole, Finish, PartsSource};
use serde_json::{Value, json};

pub const SID: &str = "sess-1";
pub const EPOCH: &str = "epoch-1";

/// `createMessageEntry({ id, role, parentID, createdAt })`.
pub fn entry<'a>(id: &'a str, role: EntryRole, parent: Option<&'a str>, created: f64) -> Entry<'a> {
    let mut e = Entry::bare(id, role, Some(created));
    e.parent_id = parent;
    e
}

pub fn user(id: &str, created: f64) -> Entry<'_> {
    entry(id, EntryRole::User, None, created)
}

pub fn assistant<'a>(id: &'a str, parent: &'a str, created: f64) -> Entry<'a> {
    entry(id, EntryRole::Assistant, Some(parent), created)
}

/// A settled assistant (`finish: 'stop'`, `time.completed`).
pub fn done<'a>(mut e: Entry<'a>, completed: f64) -> Entry<'a> {
    e.completed_at = Some(completed);
    e.finish = Some(Finish::Stop);
    e
}

pub fn with_parts<'a>(mut e: Entry<'a>, parts: &'a [EntryPart<'a>]) -> Entry<'a> {
    e.parts = PartsSource::List(parts);
    e
}

pub fn owned_id(e: &Entry<'_>) -> String {
    match &e.id {
        Cow::Borrowed(s) => (*s).to_owned(),
        Cow::Owned(s) => s.clone(),
    }
}

/// A tool call (`{ type: 'tool', tool, state: { status, input } }`).
pub fn tool(name: &str, input: Value, state: ToolState) -> ToolCall {
    ToolCall {
        tool_call_id: format!("call-{name}"),
        name: name.to_owned(),
        input: Some(input),
        output: None,
        render: None,
        error: None,
        metadata: None,
        is_error: None,
        state,
        started_at: None,
        ended_at: None,
    }
}

pub fn ev(name: &str, sequence: u64, payload: Value) -> EventEnvelope {
    let raw = json!({
        "protocolVersion": 1, "kind": "event", "name": name, "sequence": sequence,
        "sessionId": SID, "directory": "/work", "streamEpoch": EPOCH, "payload": payload,
    });
    EventEnvelope::from_json(&raw.to_string()).expect("envelope")
}

pub fn detail(messages: Value, extra: Value) -> SessionDetailResponse {
    let mut raw = json!({
        "session": {"id": SID, "directory": "/work", "createdAt": 1, "updatedAt": 1},
        "messages": messages, "lastSequence": 0,
        "isStreaming": false, "lifecycle": "idle", "streamEpoch": EPOCH,
    });
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            raw[k] = v;
        }
    }
    serde_json::from_value(raw).expect("detail")
}

pub fn user_msg(id: &str, text: &str, created: f64) -> Value {
    json!({"message": {"id": id, "sessionId": SID, "directory": "/work", "role": "user", "text": text, "createdAt": created}, "parts": []})
}

pub fn assistant_msg(
    id: &str,
    parent: &str,
    text: &str,
    created: f64,
    parts: Value,
    extra: Value,
) -> Value {
    let mut message = json!({"id": id, "sessionId": SID, "directory": "/work", "role": "assistant", "text": text, "thinking": "", "createdAt": created, "parentId": parent});
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            message[k] = v;
        }
    }
    json!({"message": message, "parts": parts})
}

pub fn extension_msg(id: &str, custom_type: &str, created: f64, extra: Value) -> Value {
    let mut message = json!({"id": id, "sessionId": SID, "directory": "/work", "role": "extension", "customType": custom_type, "createdAt": created});
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            message[k] = v;
        }
    }
    json!({"message": message, "parts": []})
}

pub fn tool_part(id: &str, index: u32, name: &str, state: &str, input: Value) -> Value {
    json!({"id": id, "index": index, "type": "tool", "toolCallId": format!("c-{id}"), "name": name, "state": state, "input": input})
}

pub fn text_part(id: &str, index: u32, text: &str) -> Value {
    json!({"id": id, "index": index, "type": "text", "text": text})
}

pub fn store_with(detail: &SessionDetailResponse) -> Store {
    let mut store = Store::with_clock(|| 50_000.0);
    store.establish_epoch(EPOCH);
    store.apply_detail(detail).expect("detail");
    store
}

pub fn apply(store: &mut Store, events: &[EventEnvelope]) -> pc_sync::Changes {
    let mut all = pc_sync::Changes::default();
    for e in events {
        let changes = store.apply_event(e);
        assert_eq!(
            changes.outcome,
            pc_sync::Outcome::Applied,
            "event {}",
            e.name()
        );
        all.merge(changes);
    }
    all
}

pub fn t(store: &Store) -> &Transcript {
    store.transcript(SID).expect("transcript")
}

/// Give test entries transcript indexes (their positions), so dirty
/// tracking applies to them like to real messages.
pub fn indexed<'a>(mut entries: Vec<Entry<'a>>) -> Vec<Entry<'a>> {
    for (i, e) in entries.iter_mut().enumerate() {
        e.message_index = Some(i);
    }
    entries
}

pub fn notice(id: &str, created: f64) -> pc_sync::Notice {
    pc_sync::Notice {
        id: id.to_owned(),
        server_id: true,
        message: format!("body-{id}"),
        level: pc_protocol::NotifyLevel::Info,
        created_at: created,
    }
}

/// `projectTurnRecords` defaults (`showTextJustificationActivity: false`,
/// `mergeHiddenUserTurns` off); the chat itself uses `TurnOptions::default()`.
pub fn ts_defaults() -> pc_timeline::turns::TurnOptions {
    pc_timeline::turns::TurnOptions {
        show_justification: false,
        reveal_all: false,
        merge_hidden_users: false,
    }
}
