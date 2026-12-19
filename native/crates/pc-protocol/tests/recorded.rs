//! Real server traffic (native/tools/fixtures/recorded, made by tools/fixtures/record.mjs) must
//! decode completely: every event typed (no Unknown/Malformed) and every delta on the fast path.

use std::path::PathBuf;

use pc_protocol::{Event, EventEnvelope, StreamItem, parse_line};

fn recorded_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/recorded")
}

#[test]
fn every_recorded_event_decodes_typed() {
    let mut events = 0;
    let mut deltas = 0;
    for entry in std::fs::read_dir(recorded_dir()).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".events.jsonl") {
            continue;
        }
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let frame: serde_json::Value = serde_json::from_str(line).unwrap();
            let data = frame["data"].as_str().unwrap();
            let full = EventEnvelope::from_json(data)
                .unwrap_or_else(|e| panic!("{}: envelope failed: {e}", path.display()));
            assert!(
                !matches!(full.event, Event::Unknown { .. } | Event::Malformed { .. }),
                "{}: {} decoded as {:?}",
                path.display(),
                full.name(),
                full.event
            );
            events += 1;
            if let StreamItem::Delta(fast) = parse_line(data).unwrap() {
                deltas += 1;
                assert_eq!(fast.to_envelope().name(), full.name());
            } else {
                assert!(
                    !full.name().ends_with(".delta"),
                    "delta missed the fast path"
                );
            }
        }
    }
    assert!(
        events > 2_000 && deltas > 2_000,
        "{events} events, {deltas} deltas"
    );
}

#[test]
fn recorded_rest_bodies_decode() {
    use pc_protocol::rest::*;
    for entry in std::fs::read_dir(recorded_dir()).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".rest.json") {
            continue;
        }
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        serde_json::from_value::<RuntimeHealth>(v["runtime"].clone())
            .unwrap_or_else(|e| panic!("{}: runtime: {e}", path.display()));
        serde_json::from_value::<SessionDetailResponse>(v["create"].clone())
            .unwrap_or_else(|e| panic!("{}: create: {e}", path.display()));
        serde_json::from_value::<PromptResult>(v["prompt"].clone())
            .unwrap_or_else(|e| panic!("{}: prompt: {e}", path.display()));
        serde_json::from_value::<SessionDetailResponse>(v["detail"].clone())
            .unwrap_or_else(|e| panic!("{}: detail: {e}", path.display()));
    }
}
