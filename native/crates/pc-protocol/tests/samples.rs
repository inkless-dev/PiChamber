//! Round-trip tests over the hand-written samples in `tests/samples/`.
//!
//! For each sample: decode, re-encode, and check that every field of the
//! original survives with the same value (`assert_covers`). That catches a
//! wrong `rename`, a missing field, and a value decoded into a fallback.

use std::fs;
use std::path::{Path, PathBuf};

use pc_protocol::rest::*;
use pc_protocol::server::*;
use pc_protocol::{
    DeltaKind, EVENT_NAMES, ErrorResponse, Event, EventEnvelope, StreamItem, parse_delta,
    parse_line,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn samples_dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/samples")
        .join(kind)
}

fn read(kind: &str, name: &str) -> String {
    let path = samples_dir(kind).join(format!("{name}.json"));
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every value in `original` is present in `encoded`. Numbers compare as
/// f64; an original `null` may be omitted.
fn assert_covers(original: &Value, encoded: &Value, path: &str) {
    match (original, encoded) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                let at = format!("{path}.{key}");
                match b.get(key) {
                    Some(other) => assert_covers(value, other, &at),
                    None if value.is_null() => {}
                    None => panic!("{at}: dropped on re-encode"),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}: array length");
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                assert_covers(x, y, &format!("{path}[{i}]"));
            }
        }
        (Value::Number(a), Value::Number(b)) => {
            assert_eq!(a.as_f64(), b.as_f64(), "{path}: number");
        }
        (a, b) => assert_eq!(a, b, "{path}"),
    }
}

#[test]
#[should_panic(expected = "dropped on re-encode")]
fn covers_detects_dropped_fields() {
    // A misspelled field is ignored on decode, so re-encoding drops it.
    let text = r#"{"providerId":"p","modelId":"m","modeld":"typo"}"#;
    round_trip::<pc_protocol::ModelRef>(text);
}

fn round_trip<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(text: &str) -> T {
    let original: Value = serde_json::from_str(text).unwrap();
    let decoded: T = serde_json::from_str(text).unwrap_or_else(|e| panic!("decode: {e}"));
    let encoded = serde_json::to_value(&decoded).unwrap();
    assert_covers(&original, &encoded, "$");
    let again: T = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, again, "decode(encode(x)) != x");
    // The `Value` path agrees with the text path.
    let via_value: T = serde_json::from_value(original).unwrap();
    assert_eq!(decoded, via_value);
    decoded
}

#[test]
fn every_event_name_has_a_typed_sample() {
    for name in EVENT_NAMES {
        let text = read("events", name);
        let envelope = EventEnvelope::from_json(&text).unwrap();
        assert_eq!(envelope.name(), *name);
        match &envelope.event {
            Event::Unknown { .. } => panic!("{name}: decoded as Unknown"),
            Event::Malformed { error, .. } => panic!("{name}: malformed: {error}"),
            _ => {}
        }
        let generic: EventEnvelope = round_trip(&text);
        assert_eq!(
            generic, envelope,
            "{name}: from_json and Deserialize disagree"
        );
    }
    let count = fs::read_dir(samples_dir("events")).unwrap().count();
    assert_eq!(count, EVENT_NAMES.len(), "a sample without an event name");
}

#[test]
fn unknown_event_name_is_kept() {
    let line = r#"{"protocolVersion":1,"kind":"event","name":"session.telepathy","sequence":7,"sessionId":"s","directory":"/w","payload":{"mood":"calm","level":3},"streamEpoch":"e","futureField":true}"#;
    let envelope = EventEnvelope::from_json(line).unwrap();
    assert_eq!(envelope.sequence, 7);
    match &envelope.event {
        Event::Unknown { name, payload } => {
            assert_eq!(name, "session.telepathy");
            assert_eq!(payload["mood"], "calm");
        }
        other => panic!("expected Unknown, got {other:?}"),
    }
    let encoded = serde_json::to_value(&envelope).unwrap();
    assert_eq!(encoded["name"], "session.telepathy");
    assert_eq!(encoded["payload"]["level"], 3);
}

#[test]
fn malformed_known_payload_does_not_fail_the_stream() {
    let line = r#"{"protocolVersion":1,"kind":"event","name":"session.queue","sequence":8,"sessionId":"s","directory":"/w","payload":{"steering":"many"}}"#;
    let envelope = EventEnvelope::from_json(line).unwrap();
    match envelope.event {
        Event::Malformed { name, payload, .. } => {
            assert_eq!(name, "session.queue");
            assert_eq!(payload["steering"], "many");
        }
        other => panic!("expected Malformed, got {other:?}"),
    }
    // A broken envelope is an error.
    assert!(EventEnvelope::from_json(r#"{"kind":"event","name":"session.queue"}"#).is_err());
}

#[test]
fn unknown_values_and_fields_are_tolerated() {
    let line = r#"{"protocolVersion":1,"kind":"event","name":"assistant.message.start","sequence":9,"sessionId":"s","directory":"/w","payload":{"messageId":"m","role":"system","startedAt":1.5,"thinkingLevel":"ludicrous","novel":{"x":1},"files":[{"type":"hologram","id":"h","index":0}]}}"#;
    let envelope = EventEnvelope::from_json(line).unwrap();
    let Event::AssistantMessageStart(start) = envelope.event else {
        panic!("not a start event");
    };
    assert_eq!(start.role.as_str(), "system");
    assert_eq!(start.thinking_level.unwrap().as_str(), "ludicrous");
    assert_eq!(start.files.unwrap()[0], pc_protocol::MessagePart::Unknown);
}

fn compact(text: &str) -> String {
    serde_json::to_string(&serde_json::from_str::<Value>(text).unwrap()).unwrap()
}

#[test]
fn fast_path_agrees_with_full_path() {
    for (name, kind) in [
        ("assistant.message.delta", DeltaKind::Text),
        ("assistant.thinking.delta", DeltaKind::Thinking),
    ] {
        let line = compact(&read("events", name));
        let fast = parse_delta(&line).unwrap_or_else(|| panic!("{name}: no fast path"));
        assert_eq!(fast.kind, kind);
        let full = EventEnvelope::from_json(&line).unwrap();
        assert_eq!(fast.to_envelope(), full, "{name}");
        assert!(matches!(parse_line(&line).unwrap(), StreamItem::Delta(_)));
    }
    // Every other sample takes the full path and decodes the same.
    for name in EVENT_NAMES.iter().filter(|n| !n.ends_with(".delta")) {
        let line = compact(&read("events", name));
        assert!(parse_delta(&line).is_none(), "{name}");
        let StreamItem::Event(envelope) = parse_line(&line).unwrap() else {
            panic!("{name}: fast path");
        };
        assert_eq!(envelope, EventEnvelope::from_json(&line).unwrap());
    }
    // Pretty-printed JSON misses the literal check but still decodes.
    let pretty = read("events", "assistant.message.delta");
    assert!(parse_delta(&pretty).is_none());
    assert!(matches!(
        EventEnvelope::from_json(&pretty).unwrap().event,
        Event::AssistantMessageDelta(_)
    ));
}

macro_rules! rest_samples {
    ($($file:literal => $ty:ty,)+) => {
        #[test]
        fn rest_samples_round_trip() {
            let mut covered = vec![$($file),+];
            covered.sort_unstable();
            let mut files: Vec<String> = fs::read_dir(samples_dir("rest"))
                .unwrap()
                .map(|e| e.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned())
                .collect();
            files.sort_unstable();
            assert_eq!(files, covered, "every REST sample needs a type");
            $(round_trip::<$ty>(&read("rest", $file));)+
        }
    };
}

rest_samples! {
    "runtime_ready" => RuntimeHealth,
    "runtime_unavailable" => RuntimeHealth,
    "projects" => ProjectListResponse,
    "sessions_list" => SessionListResponse,
    "session_detail" => SessionDetailResponse,
    "session_detail_readonly" => SessionDetailResponse,
    "session_detail_retry" => SessionDetailResponse,
    "session_messages" => SessionMessagesResponse,
    "session_create_input" => SessionCreateInput,
    "prompt_input" => PromptInput,
    "prompt_result" => PromptResult,
    "send_receipt_input" => SendReceiptInput,
    "send_receipt_accepted" => SendReceiptResult,
    "send_receipt_expired" => SendReceiptResult,
    "set_model_input" => SetModelInput,
    "set_thinking_input" => SetThinkingInput,
    "rename_input" => RenameInput,
    "providers" => ProviderListResponse,
    "commands" => CommandListResponse,
    "engines" => EngineListResponse,
    "pending_input" => PendingInputListResponse,
    "attachment_create" => AttachmentCreateResponse,
    "ui_settings" => UiSettings,
    "auth_session" => AuthSessionStatus,
    "auth_session_disabled" => AuthSessionStatus,
    "auth_login_input" => AuthLoginInput,
    "auth_login_response" => AuthLoginResponse,
    "url_token" => UrlTokenResponse,
    "health" => HealthResponse,
    "version" => VersionResponse,
    "error_structured" => ErrorResponse,
    "error_text" => ErrorResponse,
    "dialog_response_input" => pc_protocol::extension::DialogResponseInput,
}

#[test]
fn typed_details_decode_as_expected() {
    let detail: SessionDetailResponse =
        serde_json::from_str(&read("rest", "session_detail")).unwrap();
    assert_eq!(detail.messages.len(), 3);
    assert!(matches!(
        detail.messages[2].message,
        pc_protocol::Message::Extension(_)
    ));
    let pending = detail.extras.input_state.unwrap().pending.unwrap();
    assert_eq!(pending.count, 2);
    assert_eq!(detail.extras.extension_panels.unwrap().len(), 0);

    let readonly: SessionDetailResponse =
        serde_json::from_str(&read("rest", "session_detail_readonly")).unwrap();
    assert_eq!(readonly.last_sequence, -1);
    assert!(
        readonly.extras.input_state.is_none(),
        "absent means unknown"
    );

    let list: SessionListResponse = serde_json::from_str(&read("rest", "sessions_list")).unwrap();
    let row = &list.sessions[0];
    assert_eq!(
        row.input_state.as_ref().unwrap().pending,
        None,
        "null means none pending"
    );

    let receipt: SendReceiptResult = serde_json::from_str(r#"{"status":"teleported"}"#).unwrap();
    assert_eq!(receipt, SendReceiptResult::Unrecognized);

    let err: ErrorResponse = serde_json::from_str(&read("rest", "error_structured")).unwrap();
    assert_eq!(
        err.error.code(),
        Some(&pc_protocol::ErrorCode::SandboxUnavailable)
    );

    let health: RuntimeHealth = serde_json::from_str(&read("rest", "runtime_ready")).unwrap();
    assert!(health.has_capability(pc_protocol::STREAM_EPOCH_CAPABILITY));
}

#[test]
fn secrets_are_redacted_in_debug() {
    let login: AuthLoginInput = serde_json::from_str(&read("rest", "auth_login_input")).unwrap();
    let response: AuthLoginResponse =
        serde_json::from_str(&read("rest", "auth_login_response")).unwrap();
    let token: UrlTokenResponse = serde_json::from_str(&read("rest", "url_token")).unwrap();
    let debug = format!("{login:?} {response:?} {token:?}");
    for secret in ["not-a-real-password", "pct_example", "pcu_example"] {
        assert!(!debug.contains(secret), "{secret} leaked into Debug");
    }
}
