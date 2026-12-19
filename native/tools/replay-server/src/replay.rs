//! Replaying one scenario's recorded frames onto the live streams.
//!
//! Each frame keeps its recorded bytes except three rewrites: the envelope
//! `sequence` (next in the shared space), `streamEpoch` (this server's), and
//! sequence-derived ids `<role>-<sessionId>-<seq>` (so a second replay has
//! fresh message ids that still agree with their `parentId`s).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::Frame;
use crate::hub::{Shared, envelope, now_ms};

/// The assistant message streaming at abort time.
struct OpenMessage {
    original_id: String,
    text: String,
    thinking: String,
    started: Instant,
}

/// `prompt`: the posted text. The first recorded user echo carries it instead of the
/// recording's text, as a real server echoes what was sent (so a client can match its
/// optimistic row to the echo).
pub fn run(
    shared: Arc<Shared>,
    index: usize,
    prompt: Option<String>,
    abort: Receiver<()>,
    _done: Sender<()>,
) {
    let scenario = &shared.scenarios[index];
    let mut prompt = prompt;
    let start = Instant::now();
    let mut ids: HashMap<u64, u64> = HashMap::new();
    let mut open: Option<OpenMessage> = None;
    let last = scenario.frames.len().saturating_sub(1);

    for (position, frame) in scenario.frames.iter().enumerate() {
        let due = start + Duration::from_secs_f64(frame.t as f64 / 1000.0 / shared.speed);
        if wait_until(&abort, due) {
            emit_abort(&shared, index, &ids, open.take());
            return;
        }
        track(&mut open, frame);
        let mut state = shared.lock();
        let echo = (frame.name == "assistant.message.start" && frame.payload["role"] == "user")
            .then(|| prompt.take())
            .flatten();
        state.publish(&scenario.session_id, |sequence| {
            ids.insert(frame.sequence, sequence);
            let text = rewrite_frame(frame, sequence, &shared.epoch, &scenario.session_id, &ids);
            match echo {
                Some(prompt) => with_echo_text(&text, &prompt),
                None => text,
            }
        });
        if position == last {
            let session = &mut state.sessions[index];
            session.replayed = true;
            session.run = None;
        }
    }
    if scenario.frames.is_empty() {
        let mut state = shared.lock();
        state.sessions[index].replayed = true;
        state.sessions[index].run = None;
    }
}

/// Sleep until `due`; true when aborted (or the server is shutting down
/// and dropped the abort sender).
fn wait_until(abort: &Receiver<()>, due: Instant) -> bool {
    loop {
        let now = Instant::now();
        let timeout = due.saturating_duration_since(now);
        match abort.recv_timeout(timeout) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return true,
            Err(RecvTimeoutError::Timeout) if Instant::now() >= due => return false,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn track(open: &mut Option<OpenMessage>, frame: &Frame) {
    let payload = &frame.payload;
    let id = payload["messageId"].as_str().unwrap_or_default();
    match frame.name.as_str() {
        "assistant.message.start" if payload["role"] == "assistant" => {
            *open = Some(OpenMessage {
                original_id: id.to_owned(),
                text: String::new(),
                thinking: String::new(),
                started: Instant::now(),
            });
        }
        "assistant.message.delta" | "assistant.thinking.delta" => {
            if let Some(message) = open.as_mut().filter(|m| m.original_id == id) {
                let delta = payload["delta"].as_str().unwrap_or_default();
                if frame.name == "assistant.message.delta" {
                    message.text.push_str(delta);
                } else {
                    message.thinking.push_str(delta);
                }
            }
        }
        "assistant.message.end" if open.as_ref().is_some_and(|m| m.original_id == id) => {
            *open = None;
        }
        _ => {}
    }
}

/// What the daemon publishes when `sessions.abort` stops a streaming turn:
/// Pi ends the open message, `agent_end` with `stopReason: aborted` gives
/// `session.interrupted` (not streaming), the run goes idle, then the abort
/// command itself adds `session.interrupted` (streaming).
fn emit_abort(shared: &Shared, index: usize, ids: &HashMap<u64, u64>, open: Option<OpenMessage>) {
    let scenario = &shared.scenarios[index];
    let mut frames: Vec<(&str, Value)> = Vec::new();
    if let Some(message) = open {
        frames.push((
            "assistant.message.end",
            json!({
                "messageId": rewrite_ids(&message.original_id, &scenario.session_id, ids),
                "text": message.text,
                "thinking": message.thinking,
                "durationMs": message.started.elapsed().as_millis() as u64,
            }),
        ));
    }
    frames.push((
        "session.interrupted",
        json!({ "reason": "user-abort", "streaming": false }),
    ));
    frames.push((
        "session.lifecycle",
        json!({ "state": "idle", "serverNow": now_ms() }),
    ));
    frames.push((
        "session.interrupted",
        json!({ "reason": "user-abort", "streaming": true }),
    ));
    let mut state = shared.lock();
    for (name, payload) in frames {
        state.publish(&scenario.session_id, |sequence| {
            envelope(
                name,
                sequence,
                &scenario.session_id,
                &scenario.directory,
                &shared.epoch,
                payload,
            )
        });
    }
    state.sessions[index].run = None;
}

/// Replace a user `assistant.message.start` frame's `payload.text`.
fn with_echo_text(raw: &str, prompt: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(mut value) => {
            value["payload"]["text"] = prompt.into();
            value.to_string()
        }
        Err(_) => raw.to_string(),
    }
}

/// Rewrite one recorded frame for its new sequence and this server's epoch.
pub fn rewrite_frame(
    frame: &Frame,
    sequence: u64,
    epoch: &str,
    session_id: &str,
    ids: &HashMap<u64, u64>,
) -> String {
    let mut text = frame.raw.replace(
        &format!("\"streamEpoch\":\"{}\"", frame.stream_epoch),
        &format!("\"streamEpoch\":{}", Value::from(epoch)),
    );
    let needle = format!("\"sequence\":{}", frame.sequence);
    if let Some(at) = find_number(&text, &needle) {
        text.replace_range(at..at + needle.len(), &format!("\"sequence\":{sequence}"));
    }
    let text = rewrite_ids(&text, session_id, ids);
    let consistent = serde_json::from_str::<Value>(&text)
        .is_ok_and(|v| v["sequence"] == sequence && v["streamEpoch"] == epoch);
    if consistent {
        return text;
    }
    // Unexpected layout: rebuild through a Value (key order may change).
    let mut value: Value = serde_json::from_str(&frame.raw).unwrap_or(Value::Null);
    value["sequence"] = sequence.into();
    value["streamEpoch"] = epoch.into();
    rewrite_ids(&value.to_string(), session_id, ids)
}

/// First `needle` not followed by another digit.
fn find_number(haystack: &str, needle: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = haystack[from..].find(needle) {
        let at = from + found;
        let end = at + needle.len();
        if !haystack[end..].starts_with(|c: char| c.is_ascii_digit()) {
            return Some(at);
        }
        from = end;
    }
    None
}

/// Replace `<sessionId>-<recorded seq>` with `<sessionId>-<new seq>`.
pub fn rewrite_ids(text: &str, session_id: &str, ids: &HashMap<u64, u64>) -> String {
    let prefix = format!("{session_id}-");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find(&prefix) {
        let digits_at = found + prefix.len();
        out.push_str(&rest[..digits_at]);
        let digits_len = rest[digits_at..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len() - digits_at);
        let digits = &rest[digits_at..digits_at + digits_len];
        match digits.parse::<u64>().ok().and_then(|n| ids.get(&n)) {
            Some(new) => out.push_str(&new.to_string()),
            None => out.push_str(digits),
        }
        rest = &rest[digits_at + digits_len..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(raw: &str) -> Frame {
        let v: Value = serde_json::from_str(raw).unwrap();
        Frame {
            t: 0,
            raw: raw.to_owned(),
            name: v["name"].as_str().unwrap().to_owned(),
            sequence: v["sequence"].as_u64().unwrap(),
            stream_epoch: v["streamEpoch"].as_str().unwrap().to_owned(),
            payload: v["payload"].clone(),
        }
    }

    #[test]
    fn rewrites_sequence_epoch_and_ids_in_place() {
        let raw = r#"{"name":"assistant.message.start","sequence":355,"sessionId":"s1","streamEpoch":"old","payload":{"messageId":"assistant-s1-355","parentId":"user-s1-354","n":3550}}"#;
        let ids = HashMap::from([(354, 10), (355, 11)]);
        let out = rewrite_frame(&frame(raw), 11, "new", "s1", &ids);
        assert_eq!(
            out,
            r#"{"name":"assistant.message.start","sequence":11,"sessionId":"s1","streamEpoch":"new","payload":{"messageId":"assistant-s1-11","parentId":"user-s1-10","n":3550}}"#
        );
    }

    #[test]
    fn unknown_suffixes_are_kept() {
        let ids = HashMap::from([(1, 2)]);
        assert_eq!(rewrite_ids("x-s-9 s-1 s-", "s", &ids), "x-s-9 s-2 s-");
    }
}
