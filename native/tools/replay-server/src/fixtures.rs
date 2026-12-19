//! Loading `<name>.events.jsonl` + `<name>.rest.json` pairs written by
//! `tools/fixtures/record.mjs`.

use std::path::Path;

use serde_json::Value;

/// One recorded SSE data frame.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Milliseconds since the prompt was posted (0 for frames before it).
    pub t: u64,
    /// The raw `data:` JSON, byte for byte as recorded.
    pub raw: String,
    pub name: String,
    /// Recorded envelope sequence.
    pub sequence: u64,
    /// Recorded envelope epoch.
    pub stream_epoch: String,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: String,
    pub session_id: String,
    pub directory: String,
    /// Detail as created (state before the prompt).
    pub create: Value,
    /// Detail after the recorded turn.
    pub detail: Value,
    /// `GET .../messages` after the recorded turn.
    pub messages: Value,
    pub frames: Vec<Frame>,
}

/// Scenario order of `record.mjs`; others follow alphabetically.
const ORDER: [&str; 5] = ["markdown", "thinking", "tools", "long", "error"];

pub fn load_dir(dir: &Path) -> Result<Vec<Scenario>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".rest.json"))
                .map(str::to_owned)
        })
        .filter(|name| dir.join(format!("{name}.events.jsonl")).is_file())
        .collect();
    names.sort_by_key(|n| {
        (
            ORDER.iter().position(|o| o == n).unwrap_or(ORDER.len()),
            n.clone(),
        )
    });
    if names.is_empty() {
        return Err(format!("no scenarios in {}", dir.display()));
    }
    names.iter().map(|name| load(dir, name)).collect()
}

fn load(dir: &Path, name: &str) -> Result<Scenario, String> {
    let rest_path = dir.join(format!("{name}.rest.json"));
    let rest: Value = std::fs::read_to_string(&rest_path)
        .map_err(|e| format!("read {}: {e}", rest_path.display()))
        .and_then(|text| {
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", rest_path.display()))
        })?;
    let create = rest.get("create").cloned().ok_or("rest.json: no create")?;
    let detail = rest.get("detail").cloned().ok_or("rest.json: no detail")?;
    let messages = rest
        .get("messages")
        .filter(|m| m.get("messages").is_some())
        .cloned()
        .unwrap_or_else(|| detail.clone());
    let session = create.get("session").ok_or("create: no session")?;
    let session_id = str_field(session, "id")?;
    let directory = str_field(session, "directory")?;

    let events_path = dir.join(format!("{name}.events.jsonl"));
    let text = std::fs::read_to_string(&events_path)
        .map_err(|e| format!("read {}: {e}", events_path.display()))?;
    let mut frames = Vec::new();
    for (index, line) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let at = || format!("{}:{}", events_path.display(), index + 1);
        let record: Value = serde_json::from_str(line).map_err(|e| format!("{}: {e}", at()))?;
        let raw = record
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}: no data", at()))?
            .to_owned();
        let event: Value = serde_json::from_str(&raw).map_err(|e| format!("{}: {e}", at()))?;
        // Frames of other sessions were dropped by the recorder; skip any
        // stragglers rather than replay them under this session.
        if event.get("sessionId").and_then(Value::as_str) != Some(session_id.as_str()) {
            continue;
        }
        frames.push(Frame {
            t: record.get("t").and_then(Value::as_u64).unwrap_or(0),
            name: str_field(&event, "name")?,
            sequence: event
                .get("sequence")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{}: no sequence", at()))?,
            stream_epoch: str_field(&event, "streamEpoch")?,
            payload: event.get("payload").cloned().unwrap_or(Value::Null),
            raw,
        });
    }
    Ok(Scenario {
        name: name.to_owned(),
        session_id,
        directory,
        create,
        detail,
        messages,
        frames,
    })
}

fn str_field(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing string field {key}"))
}
