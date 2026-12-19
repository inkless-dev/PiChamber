//! Shared builders for the pc-sync tests (the TypeScript `baseEvent` helper).
#![allow(dead_code)]

use pc_protocol::EventEnvelope;
use pc_protocol::rest::SessionDetailResponse;
use pc_sync::{Message, PartBody, Store, Transcript};
use serde_json::{Value, json};

pub const SID: &str = "sess-1";
pub const EPOCH: &str = "epoch-1";

/// `baseEvent(name, sequence, payload, sessionId?)`, stamped with [`EPOCH`].
pub fn ev(name: &str, sequence: u64, payload: Value) -> EventEnvelope {
    ev_for(SID, name, sequence, payload)
}

pub fn ev_for(session: &str, name: &str, sequence: u64, payload: Value) -> EventEnvelope {
    let raw = json!({
        "protocolVersion": 1, "kind": "event", "name": name, "sequence": sequence,
        "sessionId": session, "directory": "/work", "streamEpoch": EPOCH, "payload": payload,
    });
    let envelope = EventEnvelope::from_json(&raw.to_string()).expect("envelope");
    assert!(
        !matches!(
            envelope.event,
            pc_protocol::Event::Malformed { .. } | pc_protocol::Event::Unknown { .. }
        ),
        "bad test event {name}: {:?}",
        envelope.event
    );
    envelope
}

/// `assistantStart()`: m1, parent u1, startedAt 1000.
pub fn assistant_start(sequence: u64) -> EventEnvelope {
    ev(
        "assistant.message.start",
        sequence,
        json!({"messageId": "m1", "role": "assistant", "parentId": "u1", "startedAt": 1000}),
    )
}

/// A session detail with defaults filled in (`session`, `lastSequence`,
/// `messages` and anything in `extra`).
pub fn detail(last_sequence: i64, messages: Value, extra: Value) -> SessionDetailResponse {
    let mut raw = json!({
        "session": {"id": SID, "directory": "/work", "createdAt": 1, "updatedAt": 1},
        "messages": messages, "lastSequence": last_sequence,
        "isStreaming": false, "lifecycle": "idle", "streamEpoch": EPOCH,
    });
    if let (Some(target), Value::Object(extra)) = (raw.as_object_mut(), extra) {
        for (key, value) in extra {
            if key == "session" {
                let session = target["session"].as_object_mut().expect("session");
                for (k, v) in value.as_object().expect("session patch") {
                    session.insert(k.clone(), v.clone());
                }
            } else {
                target.insert(key, value);
            }
        }
    }
    serde_json::from_value(raw).expect("detail")
}

pub fn user(id: &str, text: &str, created_at: f64) -> Value {
    json!({"message": {"id": id, "sessionId": SID, "directory": "/work", "role": "user", "text": text, "createdAt": created_at}, "parts": []})
}

pub fn assistant(
    id: &str,
    parent: Option<&str>,
    text: &str,
    created_at: f64,
    parts: Value,
    extra: Value,
) -> Value {
    let mut message = json!({"id": id, "sessionId": SID, "directory": "/work", "role": "assistant", "text": text, "thinking": "", "createdAt": created_at});
    if let Some(parent) = parent {
        message["parentId"] = json!(parent);
    }
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            message[k] = v;
        }
    }
    json!({"message": message, "parts": parts})
}

/// A store with the test epoch established and a fixed clock.
pub fn store() -> Store {
    let mut store = Store::with_clock(|| 50_000.0);
    store.establish_epoch(EPOCH);
    store
}

/// Apply events in order; panics if any is rejected.
pub fn apply(store: &mut Store, events: &[EventEnvelope]) {
    for e in events {
        let changes = store.apply_event(e);
        assert_eq!(
            changes.outcome,
            pc_sync::Outcome::Applied,
            "event {} #{}",
            e.name(),
            e.sequence
        );
    }
}

pub fn t(store: &Store) -> &Transcript {
    store.transcript(SID).expect("transcript")
}

pub fn msg<'a>(store: &'a Store, id: &str) -> &'a Message {
    t(store)
        .message(id)
        .unwrap_or_else(|| panic!("message {id}"))
}

/// Text of a part by id anywhere in the transcript.
pub fn part_text(store: &Store, part_id: &str) -> Option<String> {
    t(store)
        .messages()
        .iter()
        .find_map(|m| m.part(part_id))
        .and_then(|p| p.text())
        .map(|s| s.as_str().to_owned())
}

pub fn part<'a>(store: &'a Store, part_id: &str) -> &'a pc_sync::Part {
    t(store)
        .messages()
        .iter()
        .find_map(|m| m.part(part_id))
        .unwrap_or_else(|| panic!("part {part_id}"))
}

pub fn tool<'a>(store: &'a Store, part_id: &str) -> &'a pc_sync::ToolCall {
    match &part(store, part_id).body {
        PartBody::Tool(tool) => tool,
        other => panic!("not a tool: {other:?}"),
    }
}
