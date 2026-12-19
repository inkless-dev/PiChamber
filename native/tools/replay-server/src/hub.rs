//! Shared server state: the one sequence space (like a session daemon's,
//! shared by every session), the replay log, open event streams, per
//! session replay state and send receipts.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::fixtures::Scenario;

/// Retained replay window (the daemon keeps a bounded suffix too).
const LOG_CAP: usize = 50_000;

pub struct Shared {
    pub scenarios: Vec<Scenario>,
    pub epoch: String,
    pub speed: f64,
    pub heartbeat: Duration,
    pub state: Mutex<State>,
    pub shutdown: AtomicBool,
    /// `GET /api/pi/commands` rows (`commands.json` in the scenario dir, recorded from the dev
    /// server's fixture folder), the same for every folder.
    pub commands: Value,
}

struct LogEntry {
    sequence: u64,
    session_id: String,
    line: Arc<str>,
}

struct Sub {
    id: u64,
    session: Option<String>,
    tx: Sender<Arc<str>>,
}

pub struct Run {
    pub abort: Sender<()>,
    /// Disconnects when the replay thread ends; taken by the aborter.
    pub done: Option<Receiver<()>>,
    /// First sequence of this replay; the detail served meanwhile is the
    /// state as of the sequence before it.
    pub base_sequence: u64,
}

#[derive(Default)]
pub struct SessionState {
    /// A replay ran to completion: serve the recorded after-state.
    pub replayed: bool,
    pub run: Option<Run>,
}

pub struct State {
    pub sequence: u64,
    log: VecDeque<LogEntry>,
    subs: Vec<Sub>,
    next_sub: u64,
    pub sessions: Vec<SessionState>,
    /// `(session index, kind, operationId)` → accepted messageId.
    pub receipts: HashMap<(usize, String, String), String>,
    /// `GET`/`PUT /api/pi/ui-settings`, in memory only.
    pub ui_settings: serde_json::Map<String, Value>,
    /// Sessions' own plugin values (`{ pluginId: { key: value } }`), in memory only.
    pub plugin_overrides: HashMap<String, serde_json::Map<String, Value>>,
    /// Extension control values clicked since start, `(session, control)` → value.
    pub control_values: HashMap<(String, String), Value>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl State {
    pub fn new(sessions: usize) -> Self {
        Self {
            sequence: 0,
            log: VecDeque::new(),
            subs: Vec::new(),
            next_sub: 0,
            sessions: (0..sessions).map(|_| SessionState::default()).collect(),
            receipts: HashMap::new(),
            ui_settings: serde_json::Map::new(),
            plugin_overrides: HashMap::new(),
            control_values: HashMap::new(),
        }
    }

    /// Assign the next sequence, build the frame with it, log it and fan it
    /// out to every matching stream. Returns the sequence.
    pub fn publish(&mut self, session_id: &str, build: impl FnOnce(u64) -> String) -> u64 {
        self.sequence += 1;
        let sequence = self.sequence;
        let line: Arc<str> = build(sequence).into();
        self.log.push_back(LogEntry {
            sequence,
            session_id: session_id.to_owned(),
            line: line.clone(),
        });
        while self.log.len() > LOG_CAP {
            self.log.pop_front();
        }
        self.subs.retain(|sub| {
            if sub.session.as_deref().is_some_and(|s| s != session_id) {
                return true;
            }
            sub.tx.send(line.clone()).is_ok()
        });
        sequence
    }

    /// `replayLog.canReplay`: the cursor must sit inside the retained,
    /// contiguous suffix and not beyond the latest sequence.
    fn can_replay(&self, from: u64) -> bool {
        let Some(oldest) = self.log.front().map(|e| e.sequence) else {
            return false;
        };
        from + 1 >= oldest && from <= self.sequence
    }

    pub fn unsubscribe(&mut self, id: u64) {
        self.subs.retain(|s| s.id != id);
    }

    /// Shutdown: end every stream and stop every replay.
    pub fn close_all(&mut self) {
        self.subs.clear();
        for session in &mut self.sessions {
            session.run = None;
        }
    }
}

/// How an event stream asked to start.
pub struct Subscribe {
    pub session: Option<String>,
    /// `fromSequence` + `streamEpoch`.
    pub resume: Option<(u64, String)>,
}

pub struct Subscription {
    pub id: u64,
    pub rx: Receiver<Arc<str>>,
    /// Replayed frames or snapshots to write before live frames.
    pub backlog: Vec<Arc<str>>,
}

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn session_index(&self, id: &str) -> Option<usize> {
        self.scenarios.iter().position(|s| s.session_id == id)
    }

    /// The recorded body for a session's current phase.
    pub fn base_body<'a>(&'a self, state: &State, index: usize) -> &'a Value {
        let scenario = &self.scenarios[index];
        if state.sessions[index].replayed {
            &scenario.detail
        } else {
            &scenario.create
        }
    }

    /// Register a stream. Backlog choice mirrors the daemon's subscribe:
    /// same epoch and a replayable cursor replays the suffix; any other
    /// cursor (or another epoch) gets `session.snapshot` with `resync`; a
    /// fresh attach filtered to one session gets that session's snapshot.
    /// Runs under one lock, so no live frame falls between backlog and live.
    pub fn subscribe(&self, request: Subscribe) -> Subscription {
        let mut state = self.lock();
        let mut backlog = Vec::new();
        let matches = |sid: &str| request.session.as_deref().is_none_or(|s| s == sid);
        match &request.resume {
            Some((from, epoch)) if *epoch == self.epoch && state.can_replay(*from) => {
                backlog.extend(
                    state
                        .log
                        .iter()
                        .filter(|e| e.sequence > *from && matches(&e.session_id))
                        .map(|e| e.line.clone()),
                );
            }
            Some(_) => {
                for index in 0..self.scenarios.len() {
                    if matches(&self.scenarios[index].session_id) {
                        backlog.push(self.snapshot_frame(&mut state, index, true).into());
                    }
                }
            }
            None => {
                if let Some(index) = request
                    .session
                    .as_deref()
                    .and_then(|s| self.session_index(s))
                {
                    backlog.push(self.snapshot_frame(&mut state, index, false).into());
                }
            }
        }
        let (tx, rx) = channel();
        state.next_sub += 1;
        let id = state.next_sub;
        state.subs.push(Sub {
            id,
            session: request.session,
            tx,
        });
        Subscription { id, rx, backlog }
    }

    /// A `session.snapshot` for one stream only (not logged), taking the
    /// next sequence like `publishSnapshot`.
    fn snapshot_frame(&self, state: &mut State, index: usize, resync: bool) -> String {
        state.sequence += 1;
        let sequence = state.sequence;
        let scenario = &self.scenarios[index];
        let body = self.base_body(state, index);
        let running = state.sessions[index].run.is_some();
        let session = &body["session"];
        let mut snapshot = json!({
            "sessionId": scenario.session_id,
            "directory": scenario.directory,
            "isStreaming": running,
            "lifecycle": if running { "busy" } else { "idle" },
            "queue": { "steering": 0, "followUp": 0 },
            "serverNow": now_ms(),
            "lastSequence": sequence,
            "extensionControls": body.get("extensionControls").cloned().unwrap_or_else(|| json!([])),
            "extensionPanels": body.get("extensionPanels").cloned().unwrap_or_else(|| json!([])),
            "inputState": body.get("inputState").cloned().unwrap_or_else(|| json!({ "pending": null })),
            "bashExecutions": body.get("bashExecutions").cloned().unwrap_or_else(|| json!([])),
        });
        let fields = snapshot.as_object_mut().expect("object");
        if let Some(model) = session.get("model") {
            fields.insert("model".into(), model.clone());
        }
        if let Some(thinking) = session.get("thinking") {
            fields.insert("thinking".into(), thinking.clone());
        }
        let last_assistant = body["messages"]
            .as_array()
            .and_then(|m| m.iter().rev().find(|m| m["message"]["role"] == "assistant"));
        if let Some(text) = last_assistant.and_then(|m| m["message"]["text"].as_str()) {
            fields.insert("lastText".into(), text.into());
        }
        if resync {
            fields.insert("resync".into(), true.into());
        }
        envelope(
            "session.snapshot",
            sequence,
            &scenario.session_id,
            &scenario.directory,
            &self.epoch,
            json!({ "snapshot": snapshot }),
        )
    }
}

/// A server-made frame in the projected envelope shape.
pub fn envelope(
    name: &str,
    sequence: u64,
    session_id: &str,
    directory: &str,
    epoch: &str,
    payload: Value,
) -> String {
    json!({
        "protocolVersion": pc_protocol::PROTOCOL_VERSION,
        "kind": "event",
        "name": name,
        "sequence": sequence,
        "sessionId": session_id,
        "directory": directory,
        "streamEpoch": epoch,
        "payload": payload,
    })
    .to_string()
}
