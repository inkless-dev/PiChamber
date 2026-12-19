//! The `/api/terminal/ws` v3 wire format.
//!
//! Ported from `packages/web/server/lib/terminal/terminal-ws-protocol.js`
//! (framing), `runtime.js` (messages the server sends and accepts) and
//! `packages/ui/src/lib/terminalApi.ts` (the browser client).
//!
//! Every frame, both ways, is a **binary** WebSocket message: one tag byte
//! [`CONTROL_TAG_JSON`] (`0x01`) followed by a UTF-8 JSON object with `t`
//! (type) and `v` (always [`PROTOCOL_VERSION`]). The server answers a text
//! frame with a non-fatal `BAD_FRAME` error. Terminal bytes travel as JSON
//! strings (`d`, `r`, `history`), never as raw binary frames.
//!
//! Client → server: `hello`, `ping`, `attach{s}`, `detach{s}`,
//! `write{s,d}`. Server → client: `hello`, `pong`, `snapshot`, `output`,
//! `exit`, `restarted`, `error`. Create, resize, appearance, restart, close
//! and force-kill are HTTP (see [`crate::api`]).

use serde_json::{Map, Value, json};

/// `TERMINAL_WS_PATH`.
pub const TERMINAL_WS_PATH: &str = "/api/terminal/ws";
/// `TERMINAL_WS_CONTROL_TAG_JSON`.
pub const CONTROL_TAG_JSON: u8 = 0x01;
/// `TERMINAL_WS_MAX_PAYLOAD_BYTES`: the server's `ws` `maxPayload`. A larger
/// frame closes the socket (1009), so writes are split below it.
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
/// `MAX_INPUT_CHARS` in `runtime.js`: a `write` whose `d` is longer (in
/// UTF-16 code units, JavaScript's `String.length`) is refused `BAD_INPUT`.
pub const MAX_INPUT_UTF16: usize = 65_536;
/// The `v` field of every frame.
pub const PROTOCOL_VERSION: u64 = 3;
/// PTY dimension bounds enforced by create/resize/restart.
pub const MAX_COLS: u16 = 1000;
pub const MAX_ROWS: u16 = 500;

/// Mirror of `createTerminalWsControlFrame`: tag byte + JSON.
pub fn create_control_frame(payload: &Value) -> Vec<u8> {
    let json = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut frame = Vec::with_capacity(json.len() + 1);
    frame.push(CONTROL_TAG_JSON);
    frame.extend_from_slice(&json);
    frame
}

/// Mirror of `readTerminalWsControlFrame`: `None` unless the frame is at
/// least two bytes, starts with the tag, and holds a JSON object.
pub fn read_control_frame(raw: &[u8]) -> Option<Map<String, Value>> {
    if raw.len() < 2 || raw[0] != CONTROL_TAG_JSON {
        return None;
    }
    match serde_json::from_slice::<Value>(&raw[1..]) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// Lifecycle status in a `snapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStatus {
    Running,
    Exited,
    Error,
    /// Anything else the server may add later.
    Other(String),
}

impl TerminalStatus {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Error => "error",
            Self::Other(s) => s,
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "running" => Self::Running,
            "exited" => Self::Exited,
            "error" => Self::Error,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// The authoritative state sent on every `attach` (and so on every
/// reconnect): bounded, replay-safe history and the current sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub session: String,
    /// Sequence the history covers; later events have a larger `q`.
    pub seq: u64,
    /// Replay-safe scrollback (terminal query exchanges removed), ≤ 512 KiB.
    pub history: String,
    pub status: TerminalStatus,
    pub exit_code: Option<i64>,
    pub signal: Option<i64>,
    /// `node` or `bun`.
    pub runtime: Option<String>,
    /// `bun-pty` or `node-pty`.
    pub pty_backend: Option<String>,
}

/// A server `error`. `session` is absent for socket-level errors
/// (`BAD_FRAME`). Codes seen: `BAD_FRAME`, `SESSION_NOT_FOUND` (fatal),
/// `BAD_INPUT`, `NOT_RUNNING`, `WRITE_FAILED`, and on close
/// `CLOSED`/`KILLED`/`IDLE_TIMEOUT` (fatal).
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorMessage {
    pub session: Option<String>,
    pub code: Option<String>,
    pub message: String,
    pub fatal: bool,
}

/// Every v3 message, both directions.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Sent by both sides when the socket opens.
    Hello,
    /// Client keepalive; the server answers [`Message::Pong`].
    Ping,
    Pong,
    /// Register this socket for one terminal; answered by a snapshot.
    Attach {
        session: String,
    },
    /// Drop only that attachment.
    Detach {
        session: String,
    },
    /// Keyboard/paste input. Non-empty, ≤ [`MAX_INPUT_UTF16`] UTF-16 units.
    Write {
        session: String,
        data: String,
    },
    Snapshot(Snapshot),
    /// Live PTY output. `data` is byte-exact; `replay` is set only when it
    /// differs (query exchanges removed) and is what history keeps.
    Output {
        session: String,
        seq: u64,
        data: String,
        replay: Option<String>,
    },
    Exit {
        session: String,
        seq: u64,
        exit_code: Option<i64>,
        signal: Option<i64>,
    },
    /// The PTY was replaced under the same id; `history` is the new
    /// (empty) scrollback.
    Restarted {
        session: String,
        seq: u64,
        history: String,
    },
    Error(ErrorMessage),
}

impl Message {
    /// The `t` field.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Ping => "ping",
            Self::Pong => "pong",
            Self::Attach { .. } => "attach",
            Self::Detach { .. } => "detach",
            Self::Write { .. } => "write",
            Self::Snapshot(_) => "snapshot",
            Self::Output { .. } => "output",
            Self::Exit { .. } => "exit",
            Self::Restarted { .. } => "restarted",
            Self::Error(_) => "error",
        }
    }

    /// The terminal the message is about, if any.
    pub fn session(&self) -> Option<&str> {
        match self {
            Self::Attach { session }
            | Self::Detach { session }
            | Self::Write { session, .. }
            | Self::Output { session, .. }
            | Self::Exit { session, .. }
            | Self::Restarted { session, .. } => Some(session),
            Self::Snapshot(s) => Some(&s.session),
            Self::Error(e) => e.session.as_deref(),
            Self::Hello | Self::Ping | Self::Pong => None,
        }
    }

    /// The per-terminal sequence (`q`), if the message carries one.
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Snapshot(s) => Some(s.seq),
            Self::Output { seq, .. } | Self::Exit { seq, .. } | Self::Restarted { seq, .. } => {
                Some(*seq)
            }
            _ => None,
        }
    }

    /// The JSON object, with fields named as on the wire.
    pub fn to_json(&self) -> Value {
        let t = self.kind();
        let v = PROTOCOL_VERSION;
        match self {
            Self::Hello | Self::Ping | Self::Pong => json!({ "t": t, "v": v }),
            Self::Attach { session } | Self::Detach { session } => {
                json!({ "t": t, "v": v, "s": session })
            }
            Self::Write { session, data } => json!({ "t": t, "v": v, "s": session, "d": data }),
            Self::Snapshot(s) => json!({
                "t": t, "v": v, "s": s.session, "q": s.seq, "history": s.history,
                "status": s.status.as_str(), "exitCode": s.exit_code, "signal": s.signal,
                "runtime": s.runtime, "ptyBackend": s.pty_backend,
            }),
            Self::Output {
                session,
                seq,
                data,
                replay,
            } => {
                let mut value = json!({ "t": t, "v": v, "s": session, "q": seq, "d": data });
                if let Some(replay) = replay {
                    value["r"] = Value::String(replay.clone());
                }
                value
            }
            Self::Exit {
                session,
                seq,
                exit_code,
                signal,
            } => json!({
                "t": t, "v": v, "s": session, "q": seq, "exitCode": exit_code, "signal": signal,
            }),
            Self::Restarted {
                session,
                seq,
                history,
            } => json!({ "t": t, "v": v, "s": session, "q": seq, "history": history }),
            Self::Error(e) => {
                let mut value = json!({
                    "t": t, "v": v, "code": e.code, "message": e.message, "fatal": e.fatal,
                });
                if let Some(session) = &e.session {
                    value["s"] = Value::String(session.clone());
                }
                value
            }
        }
    }
}

/// Why a frame did not decode.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// Not tag + JSON object (`readTerminalWsControlFrame` → null).
    #[error("not a terminal control frame")]
    NotControlFrame,
    /// `v` is not 3 or `t` is not a string (the server's `Invalid terminal frame`).
    #[error("invalid terminal frame")]
    InvalidFrame,
    #[error("unknown terminal message type {0:?}")]
    UnknownType(String),
    #[error("terminal message {kind} is missing {field}")]
    MissingField {
        kind: &'static str,
        field: &'static str,
    },
}

/// Encode one message as a binary frame payload.
pub fn encode(message: &Message) -> Vec<u8> {
    create_control_frame(&message.to_json())
}

/// Decode one binary frame payload (server rules: tag, object, `v == 3`,
/// string `t`). Missing optional fields default the way `terminalApi.ts`
/// defaults them.
pub fn decode(raw: &[u8]) -> Result<Message, DecodeError> {
    let map = read_control_frame(raw).ok_or(DecodeError::NotControlFrame)?;
    from_json(&map)
}

/// Decode an already-parsed JSON object.
pub fn from_json(map: &Map<String, Value>) -> Result<Message, DecodeError> {
    if map.get("v").and_then(Value::as_u64) != Some(PROTOCOL_VERSION) {
        return Err(DecodeError::InvalidFrame);
    }
    let t = map
        .get("t")
        .and_then(Value::as_str)
        .ok_or(DecodeError::InvalidFrame)?;
    let str_field = |name: &str| map.get(name).and_then(Value::as_str).map(str::to_owned);
    let int_field = |name: &str| map.get(name).and_then(Value::as_i64);
    let session = |kind: &'static str| -> Result<String, DecodeError> {
        str_field("s")
            .filter(|s| !s.is_empty())
            .ok_or(DecodeError::MissingField { kind, field: "s" })
    };
    let seq = |kind: &'static str| -> Result<u64, DecodeError> {
        map.get("q")
            .and_then(Value::as_u64)
            .ok_or(DecodeError::MissingField { kind, field: "q" })
    };
    Ok(match t {
        "hello" => Message::Hello,
        "ping" => Message::Ping,
        "pong" => Message::Pong,
        "attach" => Message::Attach {
            session: session("attach")?,
        },
        "detach" => Message::Detach {
            session: session("detach")?,
        },
        "write" => Message::Write {
            session: session("write")?,
            data: str_field("d").ok_or(DecodeError::MissingField {
                kind: "write",
                field: "d",
            })?,
        },
        "snapshot" => Message::Snapshot(Snapshot {
            session: session("snapshot")?,
            seq: map.get("q").and_then(Value::as_u64).unwrap_or(0),
            history: str_field("history").unwrap_or_default(),
            status: TerminalStatus::parse(str_field("status").as_deref().unwrap_or("running")),
            exit_code: int_field("exitCode"),
            signal: int_field("signal"),
            runtime: str_field("runtime"),
            pty_backend: str_field("ptyBackend"),
        }),
        "output" => Message::Output {
            session: session("output")?,
            seq: seq("output")?,
            data: str_field("d").unwrap_or_default(),
            replay: str_field("r"),
        },
        "exit" => Message::Exit {
            session: session("exit")?,
            seq: seq("exit")?,
            exit_code: int_field("exitCode"),
            signal: int_field("signal"),
        },
        "restarted" => Message::Restarted {
            session: session("restarted")?,
            seq: seq("restarted")?,
            history: str_field("history").unwrap_or_default(),
        },
        "error" => Message::Error(ErrorMessage {
            session: str_field("s").filter(|s| !s.is_empty()),
            code: str_field("code"),
            message: str_field("message").unwrap_or_else(|| "Terminal error".to_owned()),
            fatal: map.get("fatal").and_then(Value::as_bool) == Some(true),
        }),
        other => return Err(DecodeError::UnknownType(other.to_owned())),
    })
}

/// Bytes `c` takes inside a serde_json string literal.
fn json_escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// Encode `data` as one or more `write` frames, each within the server's
/// payload cap and input-length cap. Splits only between `char`s. Empty
/// input yields no frames (the server refuses an empty `d`).
pub fn encode_write(session: &str, data: &str) -> Vec<Vec<u8>> {
    let overhead = encode(&Message::Write {
        session: session.to_owned(),
        data: String::new(),
    })
    .len();
    let budget = MAX_PAYLOAD_BYTES.saturating_sub(overhead).max(8);
    let mut frames = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    let mut units = 0;
    for (index, c) in data.char_indices() {
        let len = json_escaped_len(c);
        let c_units = c.len_utf16();
        if index > start && (bytes + len > budget || units + c_units > MAX_INPUT_UTF16) {
            frames.push(encode(&Message::Write {
                session: session.to_owned(),
                data: data[start..index].to_owned(),
            }));
            start = index;
            bytes = 0;
            units = 0;
        }
        bytes += len;
        units += c_units;
    }
    if start < data.len() {
        frames.push(encode(&Message::Write {
            session: session.to_owned(),
            data: data[start..].to_owned(),
        }));
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vectors from terminal-ws-protocol.test.js.

    #[test]
    fn fixed_path() {
        assert_eq!(TERMINAL_WS_PATH, "/api/terminal/ws");
    }

    #[test]
    fn encodes_with_tag_prefix() {
        let frame = create_control_frame(&json!({ "t": "ok", "v": 1 }));
        assert_eq!(frame[0], CONTROL_TAG_JSON);
    }

    #[test]
    fn roundtrips_control_payload() {
        let payload = json!({ "t": "b", "s": "abc123", "v": 1 });
        let frame = create_control_frame(&payload);
        assert_eq!(read_control_frame(&frame).map(Value::Object), Some(payload));
    }

    #[test]
    fn rejects_without_tag() {
        let frame = serde_json::to_vec(&json!({ "t": "b", "s": "abc123" })).unwrap();
        assert!(read_control_frame(&frame).is_none());
    }

    #[test]
    fn rejects_malformed_json() {
        let mut frame = vec![CONTROL_TAG_JSON];
        frame.extend_from_slice(b"{not json");
        assert!(read_control_frame(&frame).is_none());
    }

    #[test]
    fn rejects_empty() {
        assert!(read_control_frame(&[]).is_none());
        assert!(read_control_frame(&[CONTROL_TAG_JSON]).is_none());
    }

    #[test]
    fn rejects_non_object() {
        let mut frame = vec![CONTROL_TAG_JSON];
        frame.extend_from_slice(b"\"str\"");
        assert!(read_control_frame(&frame).is_none());
    }

    #[test]
    fn parses_from_chunks() {
        let frame = create_control_frame(&json!({ "t": "bok", "v": 1 }));
        let joined = [&frame[..2], &frame[2..]].concat();
        assert_eq!(
            read_control_frame(&joined).map(Value::Object),
            Some(json!({ "t": "bok", "v": 1 }))
        );
    }

    fn all_messages() -> Vec<Message> {
        vec![
            Message::Hello,
            Message::Ping,
            Message::Pong,
            Message::Attach {
                session: "t1".into(),
            },
            Message::Detach {
                session: "t1".into(),
            },
            Message::Write {
                session: "t1".into(),
                data: "\u{1b}[A\r\"\\ü😀".into(),
            },
            Message::Snapshot(Snapshot {
                session: "t1".into(),
                seq: 42,
                history: "$ ls\r\n".into(),
                status: TerminalStatus::Exited,
                exit_code: Some(0),
                signal: None,
                runtime: Some("bun".into()),
                pty_backend: Some("bun-pty".into()),
            }),
            Message::Output {
                session: "t1".into(),
                seq: 43,
                data: "\u{1b}]11;?\u{7}x".into(),
                replay: Some("x".into()),
            },
            Message::Output {
                session: "t1".into(),
                seq: 44,
                data: "plain".into(),
                replay: None,
            },
            Message::Exit {
                session: "t1".into(),
                seq: 45,
                exit_code: Some(130),
                signal: Some(2),
            },
            Message::Restarted {
                session: "t1".into(),
                seq: 46,
                history: String::new(),
            },
            Message::Error(ErrorMessage {
                session: None,
                code: Some("BAD_FRAME".into()),
                message: "Binary control frame required".into(),
                fatal: false,
            }),
            Message::Error(ErrorMessage {
                session: Some("t1".into()),
                code: Some("CLOSED".into()),
                message: "Terminal closed".into(),
                fatal: true,
            }),
        ]
    }

    #[test]
    fn every_message_roundtrips() {
        for message in all_messages() {
            let frame = encode(&message);
            assert_eq!(frame[0], CONTROL_TAG_JSON);
            assert_eq!(decode(&frame), Ok(message.clone()), "{}", message.kind());
        }
    }

    #[test]
    fn decodes_server_shaped_frames() {
        // Exactly what runtime.js builds (JSON.stringify drops undefined).
        let snapshot = br#"{"t":"snapshot","v":3,"s":"abc","q":7,"history":"hi","status":"running","exitCode":null,"signal":null,"runtime":"node","ptyBackend":"node-pty"}"#;
        let frame = [&[CONTROL_TAG_JSON][..], snapshot].concat();
        let Ok(Message::Snapshot(s)) = decode(&frame) else {
            panic!("snapshot")
        };
        assert_eq!(
            (s.seq, s.history.as_str(), &s.status, s.exit_code),
            (7, "hi", &TerminalStatus::Running, None)
        );

        let output = br#"{"t":"output","d":"a\u001b[6nb","r":"ab","v":3,"s":"abc","q":8}"#;
        let frame = [&[CONTROL_TAG_JSON][..], output].concat();
        assert_eq!(
            decode(&frame),
            Ok(Message::Output {
                session: "abc".into(),
                seq: 8,
                data: "a\u{1b}[6nb".into(),
                replay: Some("ab".into()),
            })
        );
    }

    #[test]
    fn decode_rules_match_server() {
        let v1 = create_control_frame(&json!({ "t": "ping", "v": 1 }));
        assert_eq!(decode(&v1), Err(DecodeError::InvalidFrame));
        let no_t = create_control_frame(&json!({ "v": 3 }));
        assert_eq!(decode(&no_t), Err(DecodeError::InvalidFrame));
        let unknown = create_control_frame(&json!({ "t": "nope", "v": 3 }));
        assert_eq!(
            decode(&unknown),
            Err(DecodeError::UnknownType("nope".into()))
        );
        let no_session = create_control_frame(&json!({ "t": "attach", "v": 3 }));
        assert!(matches!(
            decode(&no_session),
            Err(DecodeError::MissingField { field: "s", .. })
        ));
        let untagged = serde_json::to_vec(&json!({ "t": "ping", "v": 3 })).unwrap();
        assert_eq!(decode(&untagged), Err(DecodeError::NotControlFrame));
    }

    #[test]
    fn small_write_is_one_frame() {
        let frames = encode_write("t1", "ls\r");
        assert_eq!(frames.len(), 1);
        assert_eq!(
            decode(&frames[0]),
            Ok(Message::Write {
                session: "t1".into(),
                data: "ls\r".into()
            })
        );
        assert!(encode_write("t1", "").is_empty());
    }

    #[test]
    fn large_write_splits_within_caps() {
        // Quotes double when escaped, control bytes become \u00XX, emoji
        // take two UTF-16 units: exercise every budget.
        let data: String = "a\"\u{1}😀é"
            .chars()
            .cycle()
            .take(200_000)
            .collect::<String>();
        let frames = encode_write("session-id", &data);
        assert!(frames.len() > 1);
        let mut joined = String::new();
        for frame in &frames {
            assert!(frame.len() <= MAX_PAYLOAD_BYTES, "frame {}", frame.len());
            let Ok(Message::Write { data, .. }) = decode(frame) else {
                panic!("write")
            };
            assert!(data.encode_utf16().count() <= MAX_INPUT_UTF16);
            joined.push_str(&data);
        }
        assert_eq!(joined, data);
    }

    #[test]
    fn utf16_cap_applies_to_ascii() {
        let data = "x".repeat(MAX_INPUT_UTF16 + 10);
        for frame in encode_write("s", &data) {
            assert!(frame.len() <= MAX_PAYLOAD_BYTES);
        }
    }
}
