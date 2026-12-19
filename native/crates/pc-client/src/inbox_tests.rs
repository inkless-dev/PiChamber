//! Inbox coalescing, barriers, drain budgets and wakeups.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use pc_protocol::{Event, EventEnvelope, StreamItem, parse_line};

use crate::inbox::{DeltaMerge, Inbox, Item, LinkStatus, MAX_COALESCE_SCAN, ServerId};

const S: ServerId = ServerId(1);

fn env(json: String) -> EventEnvelope {
    EventEnvelope::from_json(&json).unwrap()
}

fn delta_json(
    seq: u64,
    session: &str,
    kind: &str,
    msg: &str,
    part: Option<&str>,
    index: u32,
    text: &str,
) -> String {
    let part = part
        .map(|p| format!(r#","partId":"{p}""#))
        .unwrap_or_default();
    format!(
        r#"{{"protocolVersion":1,"kind":"event","name":"assistant.{kind}.delta","sequence":{seq},"sessionId":"{session}","directory":"/w","streamEpoch":"e","payload":{{"messageId":"{msg}"{part},"contentIndex":{index},"delta":{}}}}}"#,
        serde_json::to_string(text).unwrap()
    )
}

fn text(seq: u64, session: &str, text: &str) -> EventEnvelope {
    env(delta_json(
        seq,
        session,
        "message",
        "m1",
        Some("p1"),
        0,
        text,
    ))
}

fn tool(seq: u64, session: &str, name: &str, call: &str, state: &str) -> EventEnvelope {
    env(format!(
        r#"{{"protocolVersion":1,"kind":"event","name":"session.tool.{name}","sequence":{seq},"sessionId":"{session}","directory":"/w","payload":{{"toolCallId":"{call}","partId":"tp-{call}","messageId":"m1","name":"bash","state":"{state}","output":"{seq}"}}}}"#
    ))
}

fn lifecycle(seq: u64, session: &str) -> EventEnvelope {
    env(format!(
        r#"{{"protocolVersion":1,"kind":"event","name":"session.lifecycle","sequence":{seq},"sessionId":"{session}","directory":"/w","payload":{{"state":"busy"}}}}"#
    ))
}

fn drain_all(inbox: &Inbox) -> Vec<EventEnvelope> {
    inbox
        .drain(usize::MAX, Duration::from_secs(10))
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Event { event, .. } => Some(event),
            _ => None,
        })
        .collect()
}

fn delta_text(event: &EventEnvelope) -> &str {
    match &event.event {
        Event::AssistantMessageDelta(p) | Event::AssistantThinkingDelta(p) => &p.delta,
        other => panic!("not a delta: {other:?}"),
    }
}

#[test]
fn adjacent_deltas_concatenate_and_keep_newest_envelope() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "Hello"));
    inbox.push_event(S, text(2, "a", " wor"));
    inbox.push_event(S, text(3, "a", "ld"));
    let out = drain_all(&inbox);
    assert_eq!(out.len(), 1);
    assert_eq!(delta_text(&out[0]), "Hello world");
    assert_eq!(out[0].sequence, 3);
}

#[test]
fn cumulative_and_overlapping_deltas_follow_text_delta_rules() {
    let inbox: Inbox = Inbox::with_merge(DeltaMerge::TextDeltaRules);
    inbox.push_event(S, text(1, "a", "Let"));
    inbox.push_event(S, text(2, "a", "Let me"));
    inbox.push_event(S, text(3, "a", "me look"));
    assert_eq!(delta_text(&drain_all(&inbox)[0]), "Let me look");
}

#[test]
fn concat_mode_keeps_bytes_exactly() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "**b"));
    inbox.push_event(S, text(2, "a", "*"));
    inbox.push_event(S, text(3, "a", "*x"));
    assert_eq!(delta_text(&drain_all(&inbox)[0]), "**b**x");
}

#[test]
fn different_part_kind_or_index_do_not_merge() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(
        S,
        env(delta_json(1, "a", "message", "m1", Some("p1"), 0, "x")),
    );
    inbox.push_event(
        S,
        env(delta_json(2, "a", "thinking", "m1", Some("p1"), 0, "y")),
    );
    inbox.push_event(
        S,
        env(delta_json(3, "a", "thinking", "m1", Some("p1"), 1, "z")),
    );
    inbox.push_event(S, env(delta_json(4, "a", "thinking", "m1", None, 1, "w")));
    inbox.push_event(S, env(delta_json(5, "a", "thinking", "m2", None, 1, "v")));
    assert_eq!(drain_all(&inbox).len(), 5);
}

#[test]
fn same_session_barrier_stops_merge() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    inbox.push_event(S, lifecycle(2, "a"));
    inbox.push_event(S, text(3, "a", "y"));
    let out = drain_all(&inbox);
    assert_eq!(
        out.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

#[test]
fn other_sessions_are_skipped_and_merged_entry_moves_to_tail() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    inbox.push_event(S, lifecycle(2, "b"));
    inbox.push_event(S, text(3, "b", "q"));
    inbox.push_event(S, text(4, "a", "y"));
    // Another server's identical session id is another session.
    inbox.push_event(ServerId(2), text(5, "a", "z"));
    let out = drain_all(&inbox);
    assert_eq!(
        out.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    assert_eq!(delta_text(&out[2]), "xy");
    assert_eq!(delta_text(&out[3]), "z");
}

#[test]
fn barrier_items_block_everything() {
    let inbox: Inbox<u8> = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    inbox.push_reply(7);
    inbox.push_event(S, text(2, "a", "y"));
    inbox.push_item(Item::Link {
        server: ServerId(9),
        status: LinkStatus::Connected,
    });
    inbox.push_event(S, text(3, "a", "z"));
    assert_eq!(inbox.len(), 5);
}

#[test]
fn scan_window_is_bounded() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    for n in 0..MAX_COALESCE_SCAN as u64 {
        inbox.push_event(S, lifecycle(2 + n, "other"));
    }
    inbox.push_event(S, text(1000, "a", "y"));
    assert_eq!(inbox.len(), MAX_COALESCE_SCAN + 2);
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    for n in 0..(MAX_COALESCE_SCAN as u64 - 1) {
        inbox.push_event(S, lifecycle(2 + n, "other"));
    }
    inbox.push_event(S, text(1000, "a", "y"));
    assert_eq!(inbox.len(), MAX_COALESCE_SCAN);
}

#[test]
fn tool_updates_replace_across_deltas_but_not_barriers() {
    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, tool(1, "a", "start", "t1", "running"));
    inbox.push_event(S, tool(2, "a", "update", "t1", "running"));
    inbox.push_event(S, text(3, "a", "x"));
    inbox.push_event(S, tool(4, "a", "update", "t2", "running"));
    inbox.push_event(S, tool(5, "a", "update", "t1", "running"));
    let out = drain_all(&inbox);
    // start is a barrier for nothing older; the t1 update at 2 was replaced
    // by 5, which moved to the tail.
    assert_eq!(
        out.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [1, 3, 4, 5]
    );

    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, tool(1, "a", "update", "t1", "running"));
    inbox.push_event(S, tool(2, "a", "end", "t1", "completed"));
    inbox.push_event(S, tool(3, "a", "update", "t1", "running"));
    assert_eq!(inbox.len(), 3);

    let inbox: Inbox = Inbox::new();
    inbox.push_event(S, tool(1, "a", "update", "t1", "running"));
    inbox.push_event(S, tool(2, "b", "update", "t1", "running"));
    inbox.push_event(S, tool(3, "a", "update", "t1", "running"));
    let out = drain_all(&inbox);
    assert_eq!(out.iter().map(|e| e.sequence).collect::<Vec<_>>(), [2, 3]);
}

#[test]
fn fast_path_push_matches_full_path() {
    let line = delta_json(9, "a", "thinking", "m", Some("p"), 2, "hé\n\"q\"");
    let fast = Inbox::new();
    let StreamItem::Delta(delta) = parse_line(&line).unwrap() else {
        panic!()
    };
    fast.push_delta(S, &delta);
    let full = Inbox::new();
    full.push_event(S, env(line.clone()));
    assert_eq!(drain_all(&fast), drain_all(&full));
}

#[test]
fn drain_respects_item_and_time_budgets() {
    let inbox: Inbox<u32> = Inbox::new();
    for n in 0..40 {
        inbox.push_reply(n);
    }
    let first = inbox.drain(16, Duration::from_secs(1));
    assert_eq!(first.items.len(), 16);
    assert_eq!(first.remaining, 24);
    assert_eq!(first.items[0], Item::Reply(0));
    // A zero budget still applies one item.
    let one = inbox.drain(16, Duration::ZERO);
    assert_eq!(one.items, vec![Item::Reply(16)]);
    // The time budget covers applying.
    let mut applied = Vec::new();
    let remaining = inbox.drain_with(256, Duration::from_millis(4), |item| {
        std::thread::sleep(Duration::from_millis(3));
        applied.push(item);
    });
    assert_eq!(applied.len(), 2);
    assert_eq!(remaining, 21);
    let rest = inbox.drain(256, Duration::from_secs(1));
    assert_eq!(rest.items.len(), 21);
    assert_eq!(rest.remaining, 0);
    assert_eq!(inbox.drain(16, Duration::ZERO).items.len(), 0);
}

#[test]
fn waker_fires_only_when_inbox_becomes_non_empty() {
    let inbox: Inbox<u8> = Inbox::new();
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    inbox.set_waker(Box::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    inbox.push_event(S, text(1, "a", "x"));
    inbox.push_event(S, text(2, "a", "y"));
    inbox.push_reply(1);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    inbox.drain(1, Duration::ZERO);
    inbox.push_reply(2);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    inbox.drain(16, Duration::from_secs(1));
    inbox.push_event(S, tool(3, "a", "update", "t", "running"));
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
}

#[test]
fn discard_events_keeps_other_servers_and_status_items() {
    let inbox: Inbox<u8> = Inbox::new();
    inbox.push_event(S, text(1, "a", "x"));
    inbox.push_item(Item::Link {
        server: S,
        status: LinkStatus::Disconnected,
    });
    inbox.push_event(S, lifecycle(2, "a"));
    inbox.push_event(ServerId(2), lifecycle(3, "a"));
    assert_eq!(inbox.discard_events(S), 2);
    assert_eq!(inbox.len(), 2);
}
