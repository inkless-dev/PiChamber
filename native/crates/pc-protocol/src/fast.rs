//! Borrowed fast path for the hot stream events: `assistant.message.delta`
//! and `assistant.thinking.delta`.
//!
//! [`parse_delta`] first checks the raw SSE data line for the event name as
//! a literal `"name":"assistant.…delta"` pair (the server writes compact
//! JSON). A quote inside a JSON string is always escaped, so the literal
//! cannot come from string content. On a hit the line is decoded straight
//! into [`DeltaEvent`], borrowing every string that has no escapes; no
//! `serde_json::Value` and no owned envelope are built. Anything else
//! (other events, pretty-printed JSON, a nested `name` key, a decode error)
//! returns `None`, and the caller uses [`crate::EventEnvelope::from_json`],
//! which handles every event including deltas. The two paths agree.
//!
//! Merging deltas into text is not done here: a delta may be a cumulative
//! snapshot or overlap the assembled tail (see `DeltaPayload`).

use std::borrow::Cow;
use std::sync::Arc;

use serde::Deserialize;

use crate::events::{Event, EventEnvelope};
use crate::payloads::DeltaPayload;

const MESSAGE_DELTA: &str = "assistant.message.delta";
const THINKING_DELTA: &str = "assistant.thinking.delta";

/// Which delta stream an event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaKind {
    /// `assistant.message.delta`: answer text.
    Text,
    /// `assistant.thinking.delta`: thinking text.
    Thinking,
}

impl DeltaKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => MESSAGE_DELTA,
            Self::Thinking => THINKING_DELTA,
        }
    }
}

/// A delta event borrowed from its SSE line.
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaEvent<'a> {
    pub kind: DeltaKind,
    pub protocol_version: u32,
    pub sequence: u64,
    pub session_id: Cow<'a, str>,
    pub directory: Cow<'a, str>,
    pub stream_epoch: Option<Cow<'a, str>>,
    pub stream: Option<Cow<'a, str>>,
    pub cursor: Option<Cow<'a, str>>,
    pub draft: Option<bool>,
    pub message_id: Cow<'a, str>,
    pub part_id: Option<Cow<'a, str>>,
    pub content_index: u32,
    pub delta: Cow<'a, str>,
}

impl DeltaEvent<'_> {
    /// The owned envelope the full path would produce for the same line.
    pub fn to_envelope(&self) -> EventEnvelope {
        let payload = DeltaPayload {
            message_id: self.message_id.clone().into_owned(),
            part_id: self.part_id.clone().map(Cow::into_owned),
            content_index: self.content_index,
            delta: Arc::from(self.delta.as_ref()),
        };
        EventEnvelope {
            protocol_version: self.protocol_version,
            kind: "event".to_owned(),
            sequence: self.sequence,
            session_id: self.session_id.clone().into_owned(),
            directory: self.directory.clone().into_owned(),
            stream_epoch: self.stream_epoch.clone().map(Cow::into_owned),
            stream: self.stream.clone().map(Cow::into_owned),
            cursor: self.cursor.clone().map(Cow::into_owned),
            draft: self.draft,
            event: match self.kind {
                DeltaKind::Text => Event::AssistantMessageDelta(payload),
                DeltaKind::Thinking => Event::AssistantThinkingDelta(payload),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FastPayload<'a> {
    #[serde(borrow)]
    message_id: Cow<'a, str>,
    #[serde(default, borrow)]
    part_id: Option<Cow<'a, str>>,
    content_index: u32,
    #[serde(borrow)]
    delta: Cow<'a, str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FastEnvelope<'a> {
    protocol_version: u32,
    #[serde(borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
    sequence: u64,
    #[serde(borrow)]
    session_id: Cow<'a, str>,
    #[serde(borrow)]
    directory: Cow<'a, str>,
    #[serde(borrow)]
    payload: FastPayload<'a>,
    #[serde(default, borrow)]
    stream_epoch: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    stream: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    cursor: Option<Cow<'a, str>>,
    #[serde(default)]
    draft: Option<bool>,
}

/// Cheap check: does the line look like a delta event?
pub fn peek_delta_kind(line: &str) -> Option<DeltaKind> {
    if line.contains("\"name\":\"assistant.message.delta\"") {
        Some(DeltaKind::Text)
    } else if line.contains("\"name\":\"assistant.thinking.delta\"") {
        Some(DeltaKind::Thinking)
    } else {
        None
    }
}

/// Decode a delta event borrowed from `line`, or `None` when the line is
/// not one (use the full path then).
pub fn parse_delta(line: &str) -> Option<DeltaEvent<'_>> {
    peek_delta_kind(line)?;
    let raw: FastEnvelope<'_> = serde_json::from_str(line).ok()?;
    let kind = match raw.name.as_ref() {
        MESSAGE_DELTA => DeltaKind::Text,
        THINKING_DELTA => DeltaKind::Thinking,
        _ => return None,
    };
    if raw.kind != "event" {
        return None;
    }
    Some(DeltaEvent {
        kind,
        protocol_version: raw.protocol_version,
        sequence: raw.sequence,
        session_id: raw.session_id,
        directory: raw.directory,
        stream_epoch: raw.stream_epoch,
        stream: raw.stream,
        cursor: raw.cursor,
        draft: raw.draft,
        message_id: raw.payload.message_id,
        part_id: raw.payload.part_id,
        content_index: raw.payload.content_index,
        delta: raw.payload.delta,
    })
}

/// One decoded SSE line: a borrowed delta or a full envelope.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamItem<'a> {
    Delta(DeltaEvent<'a>),
    Event(EventEnvelope),
}

/// Decode an SSE data line, taking the fast path for deltas.
pub fn parse_line(line: &str) -> Result<StreamItem<'_>, serde_json::Error> {
    if let Some(delta) = parse_delta(line) {
        return Ok(StreamItem::Delta(delta));
    }
    EventEnvelope::from_json(line).map(StreamItem::Event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrows_unescaped_strings() {
        let line = r#"{"protocolVersion":1,"kind":"event","name":"assistant.message.delta","sequence":9,"sessionId":"s1","directory":"/w","payload":{"messageId":"m1","contentIndex":0,"delta":"Hello"},"streamEpoch":"e1"}"#;
        let delta = parse_delta(line).expect("delta");
        assert!(matches!(delta.delta, Cow::Borrowed("Hello")));
        assert!(matches!(delta.session_id, Cow::Borrowed("s1")));
        assert_eq!(delta.kind, DeltaKind::Text);
    }

    #[test]
    fn escaped_text_is_owned_and_unescaped() {
        let line = r#"{"protocolVersion":1,"kind":"event","name":"assistant.thinking.delta","sequence":2,"sessionId":"s","directory":"/w","payload":{"messageId":"m","contentIndex":1,"delta":"a\nb \"q\""}}"#;
        let delta = parse_delta(line).expect("delta");
        assert_eq!(delta.delta, "a\nb \"q\"");
        assert_eq!(delta.kind, DeltaKind::Thinking);
    }

    #[test]
    fn nested_name_is_not_a_delta() {
        let line = r#"{"protocolVersion":1,"kind":"event","name":"session.tool.update","sequence":3,"sessionId":"s","directory":"/w","payload":{"toolCallId":"t","partId":"p","messageId":"m","name":"x","state":"running","input":{"name":"assistant.message.delta"}}}"#;
        assert!(peek_delta_kind(line).is_some());
        assert!(parse_delta(line).is_none());
        assert!(matches!(parse_line(line).unwrap(), StreamItem::Event(_)));
    }
}
