//! End-to-end: start the server in-process on an ephemeral port, talk to
//! it with pc-client (REST) and a raw socket (SSE), decode everything with
//! pc-protocol.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use pc_client::HttpClient;
use pc_protocol::rest::{PromptInput, SendReceiptInput, SendReceiptResult};
use pc_protocol::{Event, EventEnvelope, SendKind, StreamItem, parse_line};
use replay_server::{Config, Server};
use serde_json::Value;

const EPOCH: &str = "replaytestepoch0000000000000000a";

fn start(speed: f64, heartbeat_ms: u64) -> Server {
    Server::start(Config {
        port: 0,
        speed,
        heartbeat: Duration::from_millis(heartbeat_ms),
        stream_epoch: Some(EPOCH.into()),
        ..Config::default()
    })
    .expect("start replay server")
}

fn session_id(server: &Server, name: &str) -> String {
    server
        .scenarios()
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, id)| id)
        .expect("scenario")
}

fn recorded(name: &str) -> Value {
    let path = Config::default_scenario_dir().join(format!("{name}.rest.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn last_assistant_text(detail: &Value) -> String {
    detail["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["message"]["role"] == "assistant")
        .and_then(|m| m["message"]["text"].as_str())
        .unwrap()
        .to_owned()
}

/// One SSE frame.
#[derive(Debug, Clone)]
struct SseFrame {
    event: Option<String>,
    data: String,
}

impl SseFrame {
    fn json(&self) -> Value {
        serde_json::from_str(&self.data).unwrap()
    }
    fn is_heartbeat(&self) -> bool {
        self.event.as_deref() == Some("heartbeat")
    }
    fn name(&self) -> String {
        self.json()["name"].as_str().unwrap_or_default().to_owned()
    }
    fn sequence(&self) -> u64 {
        self.json()["sequence"].as_u64().unwrap()
    }
}

struct Sse {
    reader: BufReader<TcpStream>,
}

/// Raw GET of `/api/pi/events?<query>`; returns the status and, on 200,
/// the stream.
fn open_events(server: &Server, query: &str) -> (u16, Option<Sse>) {
    let mut stream = TcpStream::connect(server.addr()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET /api/pi/events?{query} HTTP/1.1\r\nHost: test\r\nAccept: text/event-stream\r\n\r\n"
    )
    .unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    let code: u16 = status.split_whitespace().nth(1).unwrap().parse().unwrap();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim_end().is_empty() {
            break;
        }
    }
    (code, (code == 200).then_some(Sse { reader }))
}

fn epoch_query() -> String {
    "capabilities=events.streamEpoch".to_owned()
}

impl Sse {
    fn next(&mut self) -> SseFrame {
        let mut event = None;
        let mut data = Vec::new();
        loop {
            let mut line = String::new();
            let read = self.reader.read_line(&mut line).expect("sse read");
            assert!(read > 0, "stream ended");
            let line = line.trim_end_matches('\n');
            if line.is_empty() {
                if event.is_some() || !data.is_empty() {
                    return SseFrame {
                        event,
                        data: data.join("\n"),
                    };
                }
                continue;
            }
            if let Some(name) = line.strip_prefix("event: ") {
                event = Some(name.to_owned());
            } else if let Some(d) = line.strip_prefix("data: ") {
                data.push(d.to_owned());
            }
        }
    }

    /// Next data frame, skipping heartbeats.
    fn next_data(&mut self) -> SseFrame {
        loop {
            let frame = self.next();
            if !frame.is_heartbeat() {
                return frame;
            }
        }
    }

    /// Data frames up to and including the first one `stop` accepts.
    fn until(&mut self, stop: impl Fn(&Value) -> bool) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        loop {
            let frame = self.next_data();
            let done = stop(&frame.json());
            frames.push(frame);
            if done {
                return frames;
            }
        }
    }
}

fn is_idle(event: &Value) -> bool {
    event["name"] == "session.lifecycle" && event["payload"]["state"] == "idle"
}

/// Decode with pc-protocol; panics on a broken envelope or payload.
fn decode(frame: &SseFrame) -> Option<EventEnvelope> {
    match parse_line(&frame.data).expect("envelope decodes") {
        StreamItem::Delta(delta) => {
            assert_eq!(delta.stream_epoch.as_deref(), Some(EPOCH));
            None
        }
        StreamItem::Event(envelope) => {
            assert!(
                !matches!(envelope.event, Event::Malformed { .. }),
                "malformed payload: {:?}",
                envelope.event
            );
            assert_eq!(envelope.stream_epoch.as_deref(), Some(EPOCH));
            Some(envelope)
        }
    }
}

fn prompt(client: &HttpClient, session: &str, operation: &str) -> PromptInput {
    let input = PromptInput {
        session_id: session.to_owned(),
        text: "replay".into(),
        stream_epoch: EPOCH.into(),
        message_id: Some(format!("msg-{operation}")),
        operation_id: Some(operation.to_owned()),
        ..PromptInput::default()
    };
    let result = client.send_prompt(&input, None).expect("prompt accepted");
    assert!(result.accepted);
    assert_eq!(result.message_id, format!("msg-{operation}"));
    input
}

fn assert_increasing(frames: &[SseFrame], after: u64) -> u64 {
    let mut last = after;
    for frame in frames {
        let sequence = frame.sequence();
        assert!(sequence > last, "sequence {sequence} after {last}");
        last = sequence;
    }
    last
}

/// Concatenated assistant text deltas and the final end text of the
/// last assistant message in `frames`.
fn texts(frames: &[SseFrame]) -> (String, String) {
    let end = frames
        .iter()
        .rev()
        .map(SseFrame::json)
        .find(|e| e["name"] == "assistant.message.end")
        .expect("message end");
    let id = end["payload"]["messageId"].as_str().unwrap().to_owned();
    let deltas: String = frames
        .iter()
        .map(SseFrame::json)
        .filter(|e| e["name"] == "assistant.message.delta" && e["payload"]["messageId"] == id)
        .map(|e| e["payload"]["delta"].as_str().unwrap().to_owned())
        .collect();
    (deltas, end["payload"]["text"].as_str().unwrap().to_owned())
}

#[test]
fn rest_routes_decode_with_pc_protocol() {
    let server = start(1.0, 15_000);
    let client = HttpClient::new(server.base_url(), None);

    let probe = client.probe().expect("probe");
    assert!(probe.ready());
    assert_eq!(probe.health.status, "ok");

    let runtime = client.runtime().expect("runtime");
    assert!(runtime.has_capability(pc_protocol::STREAM_EPOCH_CAPABILITY));
    assert_eq!(runtime.stream_epoch.as_deref(), Some(EPOCH));

    let projects = client.list_projects().expect("projects");
    assert_eq!(projects.projects.len(), 1);
    let directory = projects.projects[0].directory.clone();

    let list = client.list_sessions(None).expect("sessions");
    let titles: Vec<_> = list
        .sessions
        .iter()
        .map(|s| s.session.title.clone().unwrap_or_default())
        .collect();
    assert_eq!(
        titles,
        [
            "fixture markdown",
            "fixture thinking",
            "fixture tools",
            "fixture long",
            "fixture error"
        ]
    );
    assert_eq!(
        client
            .list_sessions(Some(&directory))
            .unwrap()
            .sessions
            .len(),
        5
    );

    for (name, id) in server.scenarios() {
        let detail = client.session(&id, None).expect("detail");
        assert!(detail.messages.is_empty(), "{name}: before replay");
        assert!(!detail.is_streaming);
        assert_eq!(detail.stream_epoch.as_deref(), Some(EPOCH));
        let page = client
            .session_messages(&id, &Default::default())
            .expect("messages");
        assert!(page.messages.is_empty());
    }
    assert_eq!(
        client.providers().unwrap().providers[0].models[0].id,
        "fixture-model"
    );
    // The recorded catalog (`commands.json`), decoded like the real server's.
    let commands = client.commands(Some(&directory)).unwrap().commands;
    assert!(commands.iter().any(|c| c.name == "board-recheck"));
    client.ui_settings().expect("ui settings");
    // Unknown session.
    assert!(client.session("nope", None).is_err());
}

#[test]
fn markdown_prompt_streams_and_replays_with_increasing_sequences() {
    let server = start(40.0, 15_000);
    let client = HttpClient::new(server.base_url(), None);
    let markdown = session_id(&server, "markdown");
    let (status, sse) = open_events(&server, &epoch_query());
    assert_eq!(status, 200);
    let mut sse = sse.unwrap();
    // Immediate heartbeat proves the stream is attached.
    assert!(sse.next().is_heartbeat());

    let input = prompt(&client, &markdown, "op-1");
    let first = sse.until(is_idle);
    for frame in &first {
        decode(frame);
    }
    let last_first = assert_increasing(&first, 0);
    let (deltas, end_text) = texts(&first);
    let recorded_text = last_assistant_text(&recorded("markdown")["detail"]);
    assert_eq!(deltas, end_text);
    assert_eq!(end_text, recorded_text);

    // After the replay the detail is the recorded after-state.
    let detail = client.session(&markdown, None).unwrap();
    assert_eq!(detail.messages.len(), 2);
    assert_eq!(detail.last_sequence, last_first as i64);
    let page = client
        .session_messages(
            &markdown,
            &pc_protocol::rest::MessagesQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert!(page.has_more_before);

    // Receipt lookup and dedupe.
    let lookup = SendReceiptInput {
        kind: SendKind::Prompt,
        operation_id: "op-1".into(),
        stream_epoch: Some(EPOCH.into()),
    };
    match client.send_receipt(&markdown, &lookup, None).unwrap() {
        SendReceiptResult::Accepted { receipt } => assert_eq!(receipt.message_id, "msg-op-1"),
        other => panic!("receipt {other:?}"),
    }
    let unknown = SendReceiptInput {
        operation_id: "op-never".into(),
        ..lookup.clone()
    };
    assert_eq!(
        client.send_receipt(&markdown, &unknown, None).unwrap(),
        SendReceiptResult::Unknown
    );
    let again = client.send_prompt(&input, None).unwrap();
    assert_eq!(again.deduplicated, Some(true));

    // A second prompt replays again, numbered after the first.
    prompt(&client, &markdown, "op-2");
    let second = sse.until(is_idle);
    assert_eq!(second.len(), first.len());
    assert_increasing(&second, last_first);
    let (deltas, end_text) = texts(&second);
    assert_eq!(deltas, recorded_text);
    assert_eq!(end_text, recorded_text);
    // Sequence-derived message ids are fresh on the second run.
    let first_ids: Vec<_> = first
        .iter()
        .map(|f| f.json()["payload"]["messageId"].clone())
        .collect();
    let second_start = second
        .iter()
        .map(SseFrame::json)
        .find(|e| e["name"] == "assistant.message.start" && e["payload"]["role"] == "assistant")
        .unwrap();
    assert!(!first_ids.contains(&second_start["payload"]["messageId"]));

    // A stale epoch is refused.
    let stale = PromptInput {
        stream_epoch: "other".into(),
        operation_id: Some("op-3".into()),
        ..input
    };
    assert!(client.send_prompt(&stale, None).is_err());
}

#[test]
fn resume_replays_only_unseen_frames_and_other_epoch_resyncs() {
    let server = start(40.0, 15_000);
    let client = HttpClient::new(server.base_url(), None);
    let thinking = session_id(&server, "thinking");
    let (_, sse) = open_events(&server, &epoch_query());
    let mut sse = sse.unwrap();
    prompt(&client, &thinking, "op-r");
    let all = sse.until(is_idle);
    let mid = all[all.len() / 2].sequence();
    let expected: Vec<u64> = all
        .iter()
        .map(SseFrame::sequence)
        .filter(|s| *s > mid)
        .collect();

    let (status, resumed) = open_events(
        &server,
        &format!("{}&fromSequence={mid}&streamEpoch={EPOCH}", epoch_query()),
    );
    assert_eq!(status, 200);
    let mut resumed = resumed.unwrap();
    let mut got = Vec::new();
    loop {
        let frame = resumed.next();
        if frame.is_heartbeat() {
            break;
        }
        got.push(frame.sequence());
    }
    assert_eq!(got, expected);

    // Another epoch: a resync snapshot per session instead of a replay.
    let (_, other) = open_events(
        &server,
        &format!(
            "{}&fromSequence={mid}&streamEpoch=retired&sessionId={thinking}",
            epoch_query()
        ),
    );
    let snapshot = other.unwrap().next_data();
    let envelope = decode(&snapshot).unwrap();
    match envelope.event {
        Event::SessionSnapshot(payload) => {
            assert_eq!(payload.snapshot.resync, Some(true));
            assert_eq!(payload.snapshot.session_id, thinking);
            assert!(payload.snapshot.last_text.is_some());
        }
        other => panic!("expected snapshot, got {other:?}"),
    }
    assert!(envelope.sequence > all.last().unwrap().sequence());

    // A cursor needs the epoch capability.
    let (status, _) = open_events(&server, &format!("fromSequence={mid}&streamEpoch={EPOCH}"));
    assert_eq!(status, 400);
}

#[test]
fn abort_interrupts_the_replay() {
    let server = start(1.0, 15_000);
    let client = HttpClient::new(server.base_url(), None);
    let long = session_id(&server, "long");
    let (_, sse) = open_events(&server, &epoch_query());
    let mut sse = sse.unwrap();
    prompt(&client, &long, "op-a");
    // Wait for some text to stream.
    let mut frames = sse.until(|e| e["name"] == "assistant.message.delta");
    let busy = PromptInput {
        session_id: long.clone(),
        text: "again".into(),
        stream_epoch: EPOCH.into(),
        operation_id: Some("op-busy".into()),
        ..PromptInput::default()
    };
    assert!(client.send_prompt(&busy, None).is_err());
    assert!(client.session(&long, None).unwrap().is_streaming);

    let started = Instant::now();
    client.abort(&long).expect("abort");
    assert!(started.elapsed() < Duration::from_secs(5));
    frames.extend(
        sse.until(|e| e["name"] == "session.interrupted" && e["payload"]["streaming"] == true),
    );
    let names: Vec<String> = frames.iter().map(SseFrame::name).collect();
    let tail = &names[names.len() - 4..];
    assert_eq!(
        tail,
        [
            "assistant.message.end",
            "session.interrupted",
            "session.lifecycle",
            "session.interrupted"
        ]
    );
    for frame in &frames {
        decode(frame);
    }
    // The stream saw every delta, so the partial end text is their sum.
    let (deltas, end_text) = texts(&frames);
    assert!(!end_text.is_empty());
    assert_eq!(deltas, end_text);
    let detail = client.session(&long, None).unwrap();
    assert!(!detail.is_streaming);
    // Not busy any more.
    prompt(&client, &long, "op-b");
    client.abort(&long).unwrap();
}

#[test]
fn heartbeats_are_named_events() {
    let server = start(1.0, 100);
    let (_, sse) = open_events(&server, &epoch_query());
    let mut sse = sse.unwrap();
    for _ in 0..3 {
        let frame = sse.next();
        assert!(frame.is_heartbeat());
        assert_eq!(frame.data, "{}");
    }
}

#[test]
fn every_scenario_replays_and_decodes() {
    let server = start(1000.0, 15_000);
    let client = HttpClient::new(server.base_url(), None);
    let (_, sse) = open_events(&server, &epoch_query());
    let mut sse = sse.unwrap();
    let mut last = 0;
    for (name, id) in server.scenarios() {
        prompt(&client, &id, &format!("op-{name}"));
        let frames = sse.until(is_idle);
        let recorded_frames = std::fs::read_to_string(
            Config::default_scenario_dir().join(format!("{name}.events.jsonl")),
        )
        .unwrap()
        .lines()
        .count();
        assert_eq!(frames.len(), recorded_frames, "{name}");
        for frame in &frames {
            decode(frame);
            assert_eq!(frame.json()["sessionId"], id.as_str());
        }
        last = assert_increasing(&frames, last);
        let detail = client.session(&id, None).unwrap();
        assert!(!detail.messages.is_empty(), "{name}: recorded after-state");
    }
}
