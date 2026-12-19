//! Route handlers. Status codes and error codes follow
//! `packages/web/server/lib/pi/routes.js` (`writeDaemonError`).

use std::io::{self, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use serde_json::{Value, json};

use crate::http::{Request, write_error, write_json, write_response, write_sse_head};
use crate::hub::{Run, Shared, Subscribe, now_ms};

const API_VERSION: &str = concat!("0.0.0-replay+", env!("CARGO_PKG_VERSION"));
const MESSAGE_PAGE_DEFAULT: usize = 50;
const MESSAGE_PAGE_MAX: usize = 100;
const ABORT_WAIT: Duration = Duration::from_secs(5);

pub fn handle(shared: &Arc<Shared>, request: Request, stream: &mut TcpStream) -> io::Result<()> {
    let segments: Vec<&str> = request.segments.iter().map(String::as_str).collect();
    let method = request.method.as_str();
    match (method, segments.as_slice()) {
        ("GET", ["health"]) => write_json(stream, 200, &health(true)),
        ("GET", ["api", "version"]) => write_json(stream, 200, &health(false)),
        ("GET", ["auth", "session"]) => write_json(
            stream,
            200,
            &json!({ "authenticated": true, "disabled": true }),
        ),
        ("GET", ["api", "pi", "runtime"]) => write_json(
            stream,
            200,
            &json!({
                "protocolVersion": pc_protocol::PROTOCOL_VERSION,
                "state": "ready",
                "capabilities": [pc_protocol::STREAM_EPOCH_CAPABILITY],
                "streamEpoch": shared.epoch,
            }),
        ),
        ("GET", ["api", "pi", "projects"]) => {
            let mut directories: Vec<&str> = shared
                .scenarios
                .iter()
                .map(|s| s.directory.as_str())
                .collect();
            directories.dedup();
            let projects: Vec<Value> = directories
                .iter()
                .enumerate()
                .map(|(i, d)| json!({ "directory": d, "selected": i == 0 }))
                .collect();
            write_json(stream, 200, &json!({ "projects": projects }))
        }
        ("POST", ["api", "pi", "projects", "select"]) => {
            let directory = request
                .json()
                .and_then(|b| b["directory"].as_str().map(str::to_owned));
            match directory {
                Some(d) => write_json(stream, 200, &json!({ "directory": d })),
                None => write_error(stream, 400, "INVALID_ARGUMENT"),
            }
        }
        ("GET", ["api", "pi", "providers"]) => write_json(stream, 200, &providers(shared)),
        ("GET", ["api", "pi", "plugins"]) => write_json(stream, 200, &plugins()),
        ("GET", ["api", "pi", "plugins", "sessions", id]) => {
            let overrides = shared
                .lock()
                .plugin_overrides
                .get(*id)
                .cloned()
                .unwrap_or_default();
            write_json(
                stream,
                200,
                &json!({ "sessionId": id, "overrides": overrides }),
            )
        }
        ("PUT", ["api", "pi", "plugins", plugin, "sessions", id]) => {
            set_plugin_value(shared, plugin, id, &request, stream)
        }
        ("POST", ["api", "pi", "extensions", "control"]) => run_control(shared, &request, stream),
        ("GET", ["api", "fs", "find"]) => {
            let (Some(directory), Some(query)) =
                (request.query("directory"), request.query("query"))
            else {
                return write_error(stream, 400, "INVALID_ARGUMENT");
            };
            let limit = request
                .query("limit")
                .and_then(|l| l.parse().ok())
                .unwrap_or(50);
            let directories = request.query("type") == Some("directory");
            let files = find_files(directory, query, directories, limit);
            write_json(stream, 200, &json!({ "files": files }))
        }
        ("GET", ["api", "pi", "engines"]) => write_json(stream, 200, &json!({ "engines": [] })),
        ("GET", ["api", "pi", "commands"]) => {
            let mut body = json!({ "commands": shared.commands });
            if let Some(directory) = request.query("directory") {
                body["directory"] = directory.into();
            }
            write_json(stream, 200, &body)
        }
        ("GET", ["api", "pi", "ui-settings"]) => {
            let settings = shared.lock().ui_settings.clone();
            write_json(stream, 200, &Value::Object(settings))
        }
        ("PUT", ["api", "pi", "ui-settings"]) => match request.json() {
            Some(Value::Object(settings)) => {
                shared.lock().ui_settings = settings.clone();
                write_json(stream, 200, &Value::Object(settings))
            }
            _ => write_error(stream, 400, "INVALID_ARGUMENT"),
        },
        ("GET", ["api", "pi", "events"]) => events(shared, &request, stream),
        ("GET", ["api", "pi", "sessions"]) => sessions(shared, &request, stream),
        ("GET", ["api", "pi", "sessions", "pending-input"]) => {
            let state = shared.lock();
            write_json(
                stream,
                200,
                &json!({ "sessions": [], "sequence": state.sequence, "streamEpoch": shared.epoch }),
            )
        }
        (_, ["api", "pi", "sessions", id, rest @ ..]) => {
            let Some(index) = shared.session_index(id) else {
                return write_error(stream, 404, "INVALID_SESSION");
            };
            match (method, rest) {
                ("GET", [] | ["snapshot"]) => write_json(stream, 200, &detail(shared, index)),
                ("GET", ["messages"]) => messages(shared, index, &request, stream),
                ("POST", ["prompt"]) => send(shared, index, "prompt", &request, stream),
                ("POST", ["steer"]) => send(shared, index, "steer", &request, stream),
                ("POST", ["follow-up"]) => send(shared, index, "followUp", &request, stream),
                ("POST", ["send-receipt"]) => send_receipt(shared, index, &request, stream),
                ("POST", ["abort"]) => abort(shared, index, stream),
                ("POST", [which @ ("model" | "thinking")]) => {
                    set_selection(shared, index, which, &request, stream)
                }
                // Accepted and logged; the recordings stay as they are.
                ("PATCH", []) => {
                    eprintln!(
                        "rename {id} {}",
                        request
                            .json()
                            .map(|b| b["title"].clone())
                            .unwrap_or_default()
                    );
                    write_response(stream, 204, "", b"")
                }
                ("POST", ["archive"]) => {
                    eprintln!(
                        "archive {id} {}",
                        request
                            .json()
                            .map(|b| b["archived"].clone())
                            .unwrap_or_default()
                    );
                    write_response(stream, 204, "", b"")
                }
                ("DELETE", []) => {
                    eprintln!("delete {id}");
                    write_response(stream, 204, "", b"")
                }
                _ => write_error(stream, 404, "NOT_FOUND"),
            }
        }
        _ => write_error(stream, 404, "NOT_FOUND"),
    }
}

fn health(with_timestamp: bool) -> Value {
    let mut body = json!({
        "status": "ok",
        "pichamberVersion": API_VERSION,
        "runtime": "replay",
        "deploymentKind": "host",
        "serverPlatform": std::env::consts::OS,
        "serverId": "replay-server",
        "compatibility": {
            "apiVersion": 1,
            "minClientApiVersion": 1,
            "capabilities": ["api.health.v1", "realtime.sse.v1"],
        },
    });
    if with_timestamp {
        body["timestamp"] = iso8601(now_ms()).into();
        body["pi"] = json!({ "state": "ready" });
        body["apiOnly"] = true.into();
    } else {
        body["startedAt"] = iso8601(now_ms()).into();
    }
    body
}

fn providers(shared: &Shared) -> Value {
    let model = shared
        .scenarios
        .first()
        .and_then(|s| s.create["session"].get("model"))
        .cloned()
        .unwrap_or_else(|| json!({ "providerId": "fixtures", "modelId": "fixture-model" }));
    json!({
        "providers": [{
            "id": model["providerId"],
            // As the recording server's fixture extension registers them.
            "label": "fixtures",
            "authenticated": true,
            "models": [{
                "id": model["modelId"],
                "providerId": model["providerId"],
                "label": "Fixture Model",
                "contextWindow": 200000,
                "supportsThinking": true,
                "thinkingLevels": ["off", "minimal", "low", "medium", "high"],
            }],
        }],
        "default": model,
    })
}

/// `GET /api/pi/events`: query validation as in routes.js, then the
/// subscription (backlog, an immediate heartbeat, live frames, heartbeats).
fn events(shared: &Shared, request: &Request, stream: &mut TcpStream) -> io::Result<()> {
    let from_sequence = match request.query("fromSequence") {
        None => None,
        Some(raw) => match raw.parse::<u64>() {
            // Number.isSafeInteger.
            Ok(n) if n < (1 << 53) => Some(n),
            _ => return write_error(stream, 400, "INVALID_ARGUMENT"),
        },
    };
    let stream_epoch = match request.query("streamEpoch") {
        None => None,
        Some(e) if !e.is_empty() && e.len() <= 128 => Some(e.to_owned()),
        Some(_) => return write_error(stream, 400, "INVALID_ARGUMENT"),
    };
    let has_epoch_capability = request
        .query
        .iter()
        .filter(|(k, _)| k == "capabilities")
        .flat_map(|(_, v)| v.split(','))
        .any(|c| c.trim() == pc_protocol::STREAM_EPOCH_CAPABILITY);
    if from_sequence.is_some() && (!has_epoch_capability || stream_epoch.is_none()) {
        return write_error(stream, 400, "DAEMON_PROTOCOL_MISMATCH");
    }
    if request.has_query("cursor") && !has_epoch_capability {
        return write_error(stream, 400, "DAEMON_PROTOCOL_MISMATCH");
    }
    let session = request
        .query("sessionId")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    // fromSequence requires an epoch (checked above), so zip is exact.
    let resume = from_sequence.zip(stream_epoch);

    write_sse_head(stream)?;
    let subscription = shared.subscribe(Subscribe { session, resume });
    let id = subscription.id;
    let result = (|| -> io::Result<()> {
        for line in &subscription.backlog {
            write_frame(stream, line)?;
        }
        write_heartbeat(stream)?;
        loop {
            if shared.shutdown.load(Ordering::SeqCst) {
                return Ok(());
            }
            match subscription.rx.recv_timeout(shared.heartbeat) {
                Ok(line) => write_frame(stream, &line)?,
                Err(RecvTimeoutError::Timeout) => write_heartbeat(stream)?,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    })();
    shared.lock().unsubscribe(id);
    result
}

fn write_frame(stream: &mut TcpStream, line: &str) -> io::Result<()> {
    stream.write_all(format!("data: {line}\n\n").as_bytes())?;
    stream.flush()
}

fn write_heartbeat(stream: &mut TcpStream) -> io::Result<()> {
    stream.write_all(b"event: heartbeat\ndata: {}\n\n")?;
    stream.flush()
}

fn sessions(shared: &Shared, request: &Request, stream: &mut TcpStream) -> io::Result<()> {
    if request.query("directory") == Some("") {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    }
    let state = shared.lock();
    let items: Vec<Value> = shared
        .scenarios
        .iter()
        .enumerate()
        .filter(|(_, s)| request.query("directory").is_none_or(|d| d == s.directory))
        .map(|(index, _)| {
            let session = shared.base_body(&state, index)["session"].clone();
            let running = state.sessions[index].run.is_some();
            json!({
                "updatedAt": session["updatedAt"],
                "session": session,
                "live": {
                    "lifecycle": if running { "busy" } else { "idle" },
                    "sequence": state.sequence,
                    "serverNow": now_ms(),
                },
                "inputState": { "pending": null, "sequence": state.sequence },
            })
        })
        .collect();
    let body = json!({ "sessions": items, "streamEpoch": shared.epoch });
    drop(state);
    write_json(stream, 200, &body)
}

/// Recorded detail for the current phase, restamped for this server:
/// before any completed replay the `create` body, after it the recorded
/// `detail`. While a replay runs, the body is the state as of the sequence
/// before it began (the client gets the turn from the stream).
fn detail(shared: &Shared, index: usize) -> Value {
    let state = shared.lock();
    let mut body = shared.base_body(&state, index).clone();
    stamp(shared, &state, index, &mut body);
    body
}

fn stamp(shared: &Shared, state: &crate::hub::State, index: usize, body: &mut Value) {
    let run = state.sessions[index].run.as_ref();
    body["lastSequence"] = match run {
        Some(run) => run.base_sequence.saturating_sub(1),
        None => state.sequence,
    }
    .into();
    body["isStreaming"] = run.is_some().into();
    body["lifecycle"] = if run.is_some() { "busy" } else { "idle" }.into();
    body["streamEpoch"] = shared.epoch.as_str().into();
    body["serverNow"] = now_ms().into();
}

/// `GET .../messages?before=&limit=`: newest page ending before `before`.
fn messages(
    shared: &Shared,
    index: usize,
    request: &Request,
    stream: &mut TcpStream,
) -> io::Result<()> {
    let limit = match request.query("limit") {
        None => MESSAGE_PAGE_DEFAULT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=MESSAGE_PAGE_MAX).contains(&n) => n,
            _ => return write_error(stream, 400, "INVALID_ARGUMENT"),
        },
    };
    let state = shared.lock();
    let mut body = if state.sessions[index].replayed {
        shared.scenarios[index].messages.clone()
    } else {
        shared.scenarios[index].create.clone()
    };
    stamp(shared, &state, index, &mut body);
    drop(state);
    let all = body["messages"].as_array().cloned().unwrap_or_default();
    let end = match request.query("before") {
        None => all.len(),
        Some(before) => match all.iter().position(|m| m["message"]["id"] == before) {
            Some(end) if !before.is_empty() => end,
            _ => return write_error(stream, 400, "INVALID_ARGUMENT"),
        },
    };
    let start = end.saturating_sub(limit);
    body["messages"] = Value::Array(all[start..end].to_vec());
    body["hasMoreBefore"] = (start > 0).into();
    match all.get(start).filter(|_| start > 0) {
        Some(first) => body["beforeCursor"] = first["message"]["id"].clone(),
        None => {
            if let Some(fields) = body.as_object_mut() {
                fields.remove("beforeCursor");
            }
        }
    }
    write_json(stream, 200, &body)
}

fn is_valid_operation_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(b))
}

fn is_valid_epoch(epoch: &Value) -> bool {
    epoch
        .as_str()
        .is_some_and(|e| !e.is_empty() && e.len() <= 128)
}

/// Prompt, steer or follow-up: validate like routes.js, dedupe by
/// `operationId`, then start the scenario replay and answer 202.
fn send(
    shared: &Arc<Shared>,
    index: usize,
    kind: &str,
    request: &Request,
    stream: &mut TcpStream,
) -> io::Result<()> {
    let Some(body) = request.json().filter(Value::is_object) else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    let operation_id = &body["operationId"];
    let message_id = &body["messageId"];
    if !is_valid_epoch(&body["streamEpoch"])
        || !(operation_id.is_null() || operation_id.as_str().is_some_and(is_valid_operation_id))
        || !(message_id.is_null()
            || message_id
                .as_str()
                .is_some_and(|m| (1..=512).contains(&m.len())))
    {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    }
    if body["streamEpoch"] != shared.epoch.as_str() {
        return write_error(stream, 409, "STALE_STREAM_EPOCH");
    }
    eprintln!("{kind} {}", body["text"]);
    let mut state = shared.lock();
    let receipt_key = operation_id
        .as_str()
        .map(|op| (index, kind.to_owned(), op.to_owned()));
    if let Some(existing) = receipt_key.as_ref().and_then(|k| state.receipts.get(k)) {
        let reply = json!({ "accepted": true, "messageId": existing, "deduplicated": true });
        drop(state);
        return write_json(stream, 202, &reply);
    }
    let busy = state.sessions[index].run.is_some();
    if busy && kind == "prompt" {
        drop(state);
        return write_error(stream, 400, "SESSION_BUSY");
    }
    let message_id = message_id.as_str().map(str::to_owned).unwrap_or_else(|| {
        format!(
            "replay-{}-{}",
            shared.scenarios[index].name,
            state.sequence + 1
        )
    });
    if let Some(key) = receipt_key {
        state.receipts.insert(key, message_id.clone());
    }
    // Steer and follow-up join the running turn (the daemon queues them); the recording
    // plays on unchanged.
    if busy {
        drop(state);
        return write_json(
            stream,
            202,
            &json!({ "accepted": true, "messageId": message_id }),
        );
    }
    let (abort_tx, abort_rx) = channel();
    let (done_tx, done_rx) = channel();
    state.sessions[index].run = Some(Run {
        abort: abort_tx,
        done: Some(done_rx),
        base_sequence: state.sequence + 1,
    });
    drop(state);
    let worker = Arc::clone(shared);
    let prompt = body["text"].as_str().map(str::to_owned);
    std::thread::Builder::new()
        .name(format!("replay-{}", shared.scenarios[index].name))
        .spawn(move || crate::replay::run(worker, index, prompt, abort_rx, done_tx))?;
    write_json(
        stream,
        202,
        &json!({ "accepted": true, "messageId": message_id }),
    )
}

fn send_receipt(
    shared: &Shared,
    index: usize,
    request: &Request,
    stream: &mut TcpStream,
) -> io::Result<()> {
    let Some(body) = request.json().filter(Value::is_object) else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    let kind = body["kind"].as_str().unwrap_or_default();
    let operation_id = body["operationId"].as_str().unwrap_or_default();
    let epoch = &body["streamEpoch"];
    if !["prompt", "steer", "followUp"].contains(&kind)
        || !is_valid_operation_id(operation_id)
        || !(epoch.is_null() || is_valid_epoch(epoch))
    {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    }
    // A missing or other epoch cannot prove acceptance in this lifetime.
    let receipt = (epoch == shared.epoch.as_str())
        .then(|| {
            shared
                .lock()
                .receipts
                .get(&(index, kind.to_owned(), operation_id.to_owned()))
                .cloned()
        })
        .flatten();
    let reply = match receipt {
        Some(message_id) => json!({
            "status": "accepted",
            "receipt": { "accepted": true, "messageId": message_id },
        }),
        None => json!({ "status": "unknown" }),
    };
    write_json(stream, 200, &reply)
}

/// Stop the in-flight replay; it publishes the interrupt frames itself.
/// Answers 204 once they are out (or after a bounded wait).
/// The bundled Sub-agents plugin as the dev server lists it: one composer toggle, on by
/// default.
fn plugins() -> Value {
    json!({ "plugins": [{
        "id": "subagents",
        "name": "Sub-agents",
        "description": "Let the agent hand tasks to sub-agents",
        "version": "1.0.0",
        "bundled": true,
        "enabled": true,
        "state": { "on": true },
        "stateSchema": { "on": {
            "type": "boolean", "scope": "global", "default": true,
            "label": "Sub-agents in this session",
        } },
        "contributes": { "composerToggles": [{
            "id": "subagents", "state": "on", "label": "Sub-agents", "icon": "robot-2",
            "description": "Let the agent hand tasks to sub-agents",
        }] },
    }] })
}

/// `PUT /api/pi/plugins/:id/sessions/:sessionId`: `{ key, value }`, `null` clears.
fn set_plugin_value(
    shared: &Shared,
    plugin: &str,
    session: &str,
    request: &Request,
    stream: &mut TcpStream,
) -> io::Result<()> {
    let Some(body) = request.json().filter(Value::is_object) else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    let Some(key) = body["key"].as_str() else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    eprintln!("set plugin {plugin}.{key} {}", body["value"]);
    let mut state = shared.lock();
    let all = state
        .plugin_overrides
        .entry(session.to_owned())
        .or_default();
    let own = all
        .entry(plugin.to_owned())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .map(std::mem::take)
        .unwrap_or_default();
    let mut own = own;
    if body["value"].is_null() {
        own.remove(key);
    } else {
        own.insert(key.to_owned(), body["value"].clone());
    }
    if own.is_empty() {
        all.remove(plugin);
    } else {
        all.insert(plugin.to_owned(), Value::Object(own.clone()));
    }
    drop(state);
    write_json(
        stream,
        200,
        &json!({ "id": plugin, "sessionId": session, "overrides": own }),
    )
}

/// `POST /api/pi/extensions/control`: answers `ran: true`, then publishes the control with
/// its new value, as the extension does after running the command.
fn run_control(shared: &Shared, request: &Request, stream: &mut TcpStream) -> io::Result<()> {
    let Some(body) = request.json().filter(Value::is_object) else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    let (Some(session), Some(id)) = (body["sessionId"].as_str(), body["id"].as_str()) else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    let Some(index) = shared.session_index(session) else {
        return write_error(stream, 404, "INVALID_SESSION");
    };
    let scenario = &shared.scenarios[index];
    let control = scenario.create["extensionControls"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["id"] == id))
        .cloned();
    let Some(mut control) = control else {
        return write_json(stream, 200, &json!({ "ran": false }));
    };
    eprintln!("control {id} {}", body["value"]);
    write_json(stream, 200, &json!({ "ran": true }))?;
    // A menu item runs a command; the menu itself has no value.
    if !body["value"].is_null() && control["kind"] != "menu" {
        control["value"] = body["value"].clone();
    }
    let mut state = shared.lock();
    state
        .control_values
        .insert((session.to_owned(), id.to_owned()), body["value"].clone());
    state.publish(&scenario.session_id, |sequence| {
        json!({
            "protocolVersion": 1,
            "kind": "event",
            "name": "extension.control",
            "sequence": sequence,
            "sessionId": scenario.session_id,
            "directory": scenario.directory,
            "streamEpoch": shared.epoch,
            "payload": { "control": control },
        })
        .to_string()
    });
    Ok(())
}

/// `GET /api/fs/find` over the folder on disk: names whose relative path contains the
/// query's characters in order (case-insensitive), `.git` skipped, at most `limit`.
fn find_files(root: &str, query: &str, directories: bool, limit: usize) -> Vec<Value> {
    let query: Vec<char> = query.to_lowercase().chars().collect();
    let matches = |path: &str| {
        let mut want = query.iter().peekable();
        for c in path.to_lowercase().chars() {
            if want.peek() == Some(&&c) {
                want.next();
            }
        }
        want.peek().is_none()
    };
    let mut out = Vec::new();
    let mut stack = vec![std::path::PathBuf::from(root)];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = path.is_dir();
            if name == ".git" {
                continue;
            }
            if is_dir {
                stack.push(path.clone());
            }
            let relative = path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if is_dir != directories || !matches(&relative) || out.len() >= limit {
                continue;
            }
            let mut hit = json!({
                "name": name,
                "path": path.to_string_lossy(),
                "relativePath": relative,
            });
            if !is_dir && let Some(ext) = path.extension() {
                hit["extension"] = ext.to_string_lossy().to_lowercase().into();
            }
            out.push(hit);
        }
    }
    out
}

/// `POST .../model` and `.../thinking`: 204, then the `session.model` / `session.thinking`
/// event a real server publishes, so a client sees the change land. Each call is logged
/// (`set model ...`), which tests use to check ordering against the prompt.
fn set_selection(
    shared: &Shared,
    index: usize,
    which: &str,
    request: &Request,
    stream: &mut TcpStream,
) -> io::Result<()> {
    let Some(value) = request
        .json()
        .map(|b| b[which].clone())
        .filter(|v| !v.is_null())
    else {
        return write_error(stream, 400, "INVALID_ARGUMENT");
    };
    write_response(stream, 204, "", b"")?;
    eprintln!("set {which} {value}");
    let scenario = &shared.scenarios[index];
    let mut state = shared.lock();
    state.publish(&scenario.session_id, |sequence| {
        json!({
            "protocolVersion": 1,
            "kind": "event",
            "name": format!("session.{which}"),
            "sequence": sequence,
            "sessionId": scenario.session_id,
            "directory": scenario.directory,
            "streamEpoch": shared.epoch,
            "payload": { which: value },
        })
        .to_string()
    });
    Ok(())
}

fn abort(shared: &Shared, index: usize, stream: &mut TcpStream) -> io::Result<()> {
    eprintln!("abort {}", shared.scenarios[index].session_id);
    let done = {
        let mut state = shared.lock();
        state.sessions[index].run.as_mut().and_then(|run| {
            let _ = run.abort.send(());
            run.done.take()
        })
    };
    if let Some(done) = done {
        let _ = done.recv_timeout(ABORT_WAIT);
    }
    write_response(stream, 204, "", b"")
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` (civil-from-days, H. Hinnant).
fn iso8601(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1_797_699_701_066), "2026-12-19T17:01:41.066Z");
    }

    #[test]
    fn operation_ids() {
        assert!(is_valid_operation_id("a1-b2:c.d_e"));
        assert!(!is_valid_operation_id("-a"));
        assert!(!is_valid_operation_id(""));
        assert!(!is_valid_operation_id(&"a".repeat(129)));
    }
}
