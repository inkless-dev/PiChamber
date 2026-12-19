//! Replay recorded server traffic (`native/tools/fixtures/recorded`) onto a
//! store hydrated from the create response and check the result against the
//! transcript built from the server's final `detail`.
//!
//! Compared: message order, roles, parent links, text, thinking, errors,
//! usage, model, and every part's kind, text and tool fields. Not compared,
//! by design: message and part ids (live frames use the daemon's synthetic
//! `assistant-<sid>-<seq>` ids, details use Pi entry ids), `createdAt`,
//! `durationMs` (live ends carry it, the detail omits it) and tool
//! timestamps (clock-shifted). An empty tool `metadata` object (live
//! `session.tool.end`) equals an absent one (detail projection).

use std::path::PathBuf;

use pc_protocol::SendKind;
use pc_protocol::rest::{PromptResult, SessionDetailResponse};
use pc_protocol::{StreamItem, parse_line};
use pc_sync::hydrate::transcript_from_detail;
use pc_sync::{
    Delivery, Lifecycle, Outcome, PartBody, SendOutcome, SendRequest, Store, Transcript,
};
use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/recorded")
}

struct Scenario {
    create: SessionDetailResponse,
    detail: SessionDetailResponse,
    prompt: PromptResult,
    lines: Vec<String>,
}

fn load(name: &str) -> Scenario {
    let rest: Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures().join(format!("{name}.rest.json"))).expect("rest"),
    )
    .expect("rest json");
    let events =
        std::fs::read_to_string(fixtures().join(format!("{name}.events.jsonl"))).expect("events");
    let lines = events
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let record: Value = serde_json::from_str(line).expect("record");
            record["data"].as_str().expect("data").to_owned()
        })
        .collect();
    Scenario {
        create: serde_json::from_value(rest["create"].clone()).expect("create"),
        detail: serde_json::from_value(rest["detail"].clone()).expect("detail"),
        prompt: serde_json::from_value(rest["prompt"].clone()).expect("prompt"),
        lines,
    }
}

/// Observable shape of a transcript, ids replaced by positions.
fn shape(t: &Transcript) -> Vec<String> {
    let messages = t.messages();
    messages
        .iter()
        .map(|m| {
            let parent = m.parent_id.as_deref().map(|p| {
                t.position(p).map_or_else(|| format!("?{p}"), |index| index.to_string())
            });
            let parts: Vec<String> = m
                .parts
                .iter()
                .map(|part| match &part.body {
                    PartBody::Text(text) => format!("text:{:?}", text.as_str()),
                    PartBody::Thinking(text) => format!("thinking:{:?}", text.as_str()),
                    PartBody::Tool(tool) => format!(
                        "tool:{}:{}:{:?}:{:?}:{:?}:{:?}:{:?}",
                        tool.name,
                        tool.state,
                        tool.input,
                        tool.output,
                        tool.error,
                        // Live tool ends send `metadata: {}`; details omit an
                        // empty object. Same meaning.
                        tool.metadata.as_ref().filter(|m| m.as_object().is_none_or(|o| !o.is_empty())),
                        tool.is_error
                    ),
                    other => format!("{other:?}"),
                })
                .collect();
            format!(
                "{:?} parent={parent:?} text={:?} thinking={:?} error={:?} usage={:?} model={:?} parts={parts:#?}",
                m.role, m.text, m.thinking, m.error, m.usage, m.model
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Mode {
    /// Frames decoded with `parse_line` (fast delta path).
    Fast,
    /// Every frame decoded as a full envelope.
    Full,
}

fn replay(name: &str, mode: Mode, optimistic: bool) -> (Store, Scenario) {
    let scenario = load(name);
    let mut store = Store::with_clock(|| 1_797_699_900_000.0);
    store.apply_detail(&scenario.create).expect("create detail");
    let session_id = scenario.create.session.id.clone();
    let user_text = scenario
        .detail
        .messages
        .iter()
        .find_map(|v| match &v.message {
            pc_protocol::Message::User(u) => Some(u.text.clone()),
            _ => None,
        })
        .expect("user message");
    if optimistic {
        let (input, changes) = store
            .begin_send(SendRequest {
                session_id: session_id.clone(),
                text: user_text.clone(),
                kind: SendKind::Prompt,
                operation_id: "op-1".into(),
            })
            .expect("send");
        assert_eq!(input.message_id.as_deref(), Some("msg_op-1"));
        assert!(changes.session(&session_id).is_some());
        let t = store.transcript(&session_id).expect("transcript");
        assert_eq!(
            t.messages().last().map(|m| m.delivery),
            Some(Delivery::Optimistic)
        );
        store.on_send_result("op-1", SendOutcome::Accepted(scenario.prompt.clone()));
    }
    for line in &scenario.lines {
        let changes = match mode {
            Mode::Fast => store.apply(&parse_line(line).expect("frame")),
            Mode::Full => store.apply(&StreamItem::Event(
                pc_protocol::EventEnvelope::from_json(line).expect("frame"),
            )),
        };
        assert!(
            matches!(changes.outcome, Outcome::Applied | Outcome::Duplicate),
            "{name}: {:?} for {line}",
            changes.outcome
        );
    }
    (store, scenario)
}

fn check(name: &str) {
    for (mode, optimistic) in [(Mode::Fast, false), (Mode::Full, false), (Mode::Fast, true)] {
        let (store, scenario) = replay(name, mode, optimistic);
        let id = &scenario.detail.session.id;
        let live = store.transcript(id).expect("live transcript");
        let expected = transcript_from_detail(&scenario.detail, 0.0);
        assert_eq!(
            shape(live),
            shape(&expected),
            "{name}: replayed transcript differs from the final detail"
        );
        assert_eq!(*live.lifecycle(), Lifecycle::Idle, "{name}: lifecycle");
        assert!(
            live.streaming_message_ids().is_empty(),
            "{name}: stream ownership left over"
        );
        for message in live.messages() {
            assert!(
                !message.streaming,
                "{name}: message {} still streaming",
                message.id
            );
            assert!(
                message.parts.iter().all(|p| !p.streaming),
                "{name}: part still streaming"
            );
            assert_eq!(
                message.delivery,
                Delivery::Confirmed,
                "{name}: optimistic row left over"
            );
        }
        assert_eq!(live.model(), expected.model(), "{name}: model");
        // The send settled (echoed + accepted) and left the outbox.
        assert!(
            store.outbox().is_empty(),
            "{name}: outbox {:?}",
            store.outbox()
        );
        // The detail now commits on top without changing the shape.
        let mut store = store;
        store.apply_detail(&scenario.detail).expect("final detail");
        let committed = store.transcript(id).expect("committed");
        assert_eq!(
            shape(committed),
            shape(&expected),
            "{name}: committed detail"
        );
        let cursor = store.cursor_for_reconnect();
        assert_eq!(
            cursor.stream_epoch.as_deref(),
            scenario.detail.stream_epoch.as_deref()
        );
        assert_eq!(
            cursor.from_sequence,
            Some(scenario.detail.last_sequence as u64)
        );
    }
}

#[test]
fn markdown_replay_matches_detail() {
    check("markdown");
}

#[test]
fn thinking_replay_matches_detail() {
    check("thinking");
}

#[test]
fn tools_replay_matches_detail() {
    check("tools");
}

#[test]
fn long_replay_matches_detail() {
    check("long");
}

#[test]
fn error_replay_matches_detail() {
    check("error");
}

/// The optimistic row keeps its row key through the echo, which re-keys it
/// to the server's synthetic id.
#[test]
fn optimistic_send_is_rekeyed_by_the_recorded_echo() {
    let (store, scenario) = replay("tools", Mode::Fast, true);
    let t = store
        .transcript(&scenario.detail.session.id)
        .expect("transcript");
    let user = &t.messages()[0];
    assert!(user.id.starts_with("user-"), "{}", user.id);
    assert_eq!(user.row_key, "msg_op-1");
    assert_eq!(
        t.messages()
            .iter()
            .filter(|m| m.role == pc_sync::Role::User)
            .count(),
        1
    );
    // The client id still resolves to the row.
    assert_eq!(t.position("msg_op-1"), Some(0));
}

/// Append epochs stay put while recorded deltas stream into a part.
#[test]
fn recorded_deltas_keep_append_epochs() {
    let scenario = load("long");
    let mut store = Store::with_clock(|| 0.0);
    store.apply_detail(&scenario.create).expect("create");
    let id = scenario.create.session.id.clone();
    let mut seen: Option<(String, pc_sync::AppendEpoch)> = None;
    let mut text_only = 0;
    for line in &scenario.lines {
        let item = parse_line(line).expect("frame");
        let is_delta = matches!(item, StreamItem::Delta(_));
        let changes = store.apply(&item);
        let Some(t) = store.transcript(&id) else {
            continue;
        };
        let Some(part) = t
            .streaming_assistant()
            .and_then(|m| m.parts.iter().find(|p| p.text().is_some()))
        else {
            continue;
        };
        let epoch = part.text().expect("text").epoch();
        if is_delta {
            if let Some((part_id, previous)) = &seen
                && *part_id == part.id
            {
                assert_eq!(previous.epoch, epoch.epoch, "pure appends keep the epoch");
                assert!(epoch.generation > previous.generation);
                if changes.session(&id).is_some_and(|c| c.text_only) {
                    text_only += 1;
                }
            }
            seen = Some((part.id.clone(), epoch));
        }
    }
    assert!(
        text_only > 2000,
        "most deltas are text-only changes ({text_only})"
    );
}
