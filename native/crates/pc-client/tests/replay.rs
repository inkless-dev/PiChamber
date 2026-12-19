//! Replays recorded server streams (`native/tools/fixtures/recorded`)
//! through the SSE framer and the inbox, with heartbeats, comments, CRLF
//! frames and arbitrary chunk splits, draining at random points like a UI
//! would. Checks that coalescing keeps order and assembled text.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use pc_client::text_delta::apply_text_delta;
use pc_client::{DeltaMerge, Inbox, Item, ServerId, SseFramer};
use pc_protocol::{Event, EventEnvelope, StreamItem, parse_line};

const S: ServerId = ServerId(7);

fn recorded() -> Vec<(String, Vec<String>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/recorded");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".events.jsonl") {
            continue;
        }
        let lines = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                let frame: serde_json::Value = serde_json::from_str(line).unwrap();
                frame["data"].as_str().unwrap().to_owned()
            })
            .collect();
        out.push((name, lines));
    }
    out.sort();
    assert!(out.len() >= 5, "expected the recorded fixtures");
    out
}

/// Tiny deterministic PRNG.
struct Rng(u64);
impl Rng {
    fn next(&mut self, max: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % max.max(1)
    }
}

fn to_sse(lines: &[String], rng: &mut Rng) -> Vec<u8> {
    let mut out = b": connected\n\n".to_vec();
    for (n, line) in lines.iter().enumerate() {
        if n % 7 == 3 {
            out.extend_from_slice(b"event: heartbeat\ndata: {}\n\n");
        }
        let eol: &[u8] = if rng.next(3) == 0 { b"\r\n" } else { b"\n" };
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(eol);
        out.extend_from_slice(eol);
    }
    out
}

type PartKey = (String, String, Option<String>, &'static str, u32);

#[derive(Default)]
struct Assembled {
    /// Plain concatenation per part.
    concat: HashMap<PartKey, String>,
    /// `applyAssistantTextDelta` per part (what the React reducer does).
    rules: HashMap<PartKey, String>,
    /// toolCallId -> last update.
    last_tool: HashMap<String, serde_json::Value>,
    /// Every event that is not a delta or tool update, in order.
    others: Vec<(u64, String)>,
    /// messageId -> final text from `assistant.message.end`.
    ends: HashMap<String, String>,
    count: usize,
}

impl Assembled {
    fn apply(&mut self, event: &EventEnvelope) {
        self.count += 1;
        match &event.event {
            Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) => {
                let kind = if matches!(event.event, Event::AssistantMessageDelta(_)) {
                    "text"
                } else {
                    "thinking"
                };
                let key = (
                    event.session_id.clone(),
                    p.message_id.clone(),
                    p.part_id.clone(),
                    kind,
                    p.content_index,
                );
                self.concat
                    .entry(key.clone())
                    .or_default()
                    .push_str(&p.delta);
                let entry = self.rules.entry(key).or_default();
                *entry = apply_text_delta(entry, &p.delta);
            }
            Event::ToolUpdate(p) => {
                self.last_tool
                    .insert(p.tool_call_id.clone(), serde_json::to_value(p).unwrap());
            }
            other => {
                if let Event::AssistantMessageEnd(end) = other
                    && let Some(text) = &end.text
                {
                    self.ends.insert(end.message_id.clone(), text.clone());
                }
                self.others.push((event.sequence, other.name().to_owned()));
            }
        }
    }
}

/// Compare maps without dumping megabytes of text on failure.
fn same(a: &HashMap<PartKey, String>, b: &HashMap<PartKey, String>) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("{} parts vs {}", a.len(), b.len()));
    }
    for (key, left) in a {
        let right = b.get(key).ok_or_else(|| format!("missing part {key:?}"))?;
        if left != right {
            let at = left
                .bytes()
                .zip(right.bytes())
                .take_while(|(x, y)| x == y)
                .count();
            return Err(format!(
                "part {key:?} differs at byte {at} ({} vs {} bytes)",
                left.len(),
                right.len()
            ));
        }
    }
    Ok(())
}

fn replay(name: &str, lines: &[String], seed: u64, merge: DeltaMerge) -> (Assembled, Assembled) {
    let mut rng = Rng(seed * 0x9E37_79B9 + 1);
    // Reference: every line decoded directly, applied one by one.
    let mut expected = Assembled::default();
    for line in lines {
        expected.apply(&EventEnvelope::from_json(line).unwrap());
    }
    let bytes = to_sse(lines, &mut rng);
    let inbox: Inbox = Inbox::with_merge(merge);
    let mut framer = SseFramer::new();
    let mut got = Assembled::default();
    let mut sequences: HashMap<String, u64> = HashMap::new();
    let mut drain = |inbox: &Inbox, max: usize, got: &mut Assembled| {
        for item in inbox.drain(max, Duration::from_secs(1)).items {
            let Item::Event { server, event } = item else {
                panic!("unexpected item")
            };
            assert_eq!(server, S);
            let last = sequences.entry(event.session_id.clone()).or_insert(0);
            assert!(event.sequence > *last, "{name}: sequence went backwards");
            *last = event.sequence;
            got.apply(&event);
        }
    };
    let mut rest: &[u8] = &bytes;
    while !rest.is_empty() {
        let take = (1 + rng.next(700) as usize).min(rest.len());
        let (chunk, tail) = rest.split_at(take);
        rest = tail;
        framer
            .push(chunk, |frame| {
                if frame.is_heartbeat() {
                    return;
                }
                match parse_line(&frame.data).unwrap() {
                    StreamItem::Delta(delta) => inbox.push_delta(S, &delta),
                    StreamItem::Event(event) => inbox.push_event(S, event),
                }
            })
            .unwrap();
        if rng.next(4) == 0 {
            drain(&inbox, if rng.next(2) == 0 { 16 } else { 256 }, &mut got);
        }
    }
    drain(&inbox, usize::MAX, &mut got);
    assert_eq!(
        got.others, expected.others,
        "{name}: barrier events changed"
    );
    assert_eq!(
        got.last_tool, expected.last_tool,
        "{name}: tool snapshots differ"
    );
    (expected, got)
}

#[test]
fn concat_coalescing_preserves_order_and_text() {
    let mut total_in = 0;
    let mut total_out = 0;
    for (name, lines) in recorded() {
        for seed in [1u64, 99, 12345] {
            let (expected, got) = replay(&name, &lines, seed, DeltaMerge::Concat);
            if let Err(why) = same(&got.concat, &expected.concat) {
                panic!("{name}: concatenated text changed: {why}");
            }
            total_in += expected.count;
            total_out += got.count;
        }
    }
    assert!(
        total_out * 2 < total_in,
        "too little coalescing ({total_out} of {total_in})"
    );
}

#[test]
fn recorded_deltas_are_plain_suffixes() {
    // The server sends pure suffix deltas: concatenation reproduces the
    // authoritative `assistant.message.end` text.
    for (name, lines) in recorded() {
        let (expected, _) = replay(&name, &lines, 7, DeltaMerge::Concat);
        for (message, final_text) in &expected.ends {
            let mut parts: Vec<_> = expected
                .concat
                .iter()
                .filter(|(k, _)| &k.1 == message && k.3 == "text")
                .collect();
            parts.sort_by_key(|(k, _)| k.4);
            let assembled: String = parts.into_iter().map(|(_, v)| v.as_str()).collect();
            if !assembled.is_empty() {
                assert!(
                    assembled.trim_end() == final_text.trim_end(),
                    "{name}: {message} differs from message.end"
                );
            }
        }
    }
}

#[test]
fn text_delta_rules_mode_matches_per_delta_rules_on_fixtures() {
    for (name, lines) in recorded() {
        let (expected, got) = replay(&name, &lines, 3, DeltaMerge::TextDeltaRules);
        if let Err(why) = same(&got.rules, &expected.rules) {
            panic!("{name}: rule folding diverged from per-delta rules: {why}");
        }
    }
}
