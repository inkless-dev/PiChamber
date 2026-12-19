//! Recorded server traffic (`native/tools/fixtures/recorded`): rows from
//! each scenario's final `detail`, and the incremental cache checked
//! against a full rebuild after every replayed frame.

use std::path::PathBuf;

use pc_protocol::parse_line;
use pc_protocol::rest::SessionDetailResponse;
use pc_sync::{Outcome, Store, Transcript};
use pc_timeline::{
    Dirty, HeaderStatus, ProjectOptions, RailItem, Row, RowKind, TimelineCache, ViewStates,
    project, resolve_part,
};
use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/recorded")
}

fn rest(name: &str) -> Value {
    let raw = std::fs::read_to_string(fixtures().join(format!("{name}.rest.json"))).expect("rest");
    serde_json::from_str(&raw).expect("rest json")
}

fn detail_store(name: &str) -> (Store, String) {
    let detail: SessionDetailResponse =
        serde_json::from_value(rest(name)["detail"].clone()).expect("detail");
    let mut store = Store::with_clock(|| 1_797_699_900_000.0);
    store.apply_detail(&detail).expect("apply detail");
    (store, detail.session.id)
}

fn rows_of(t: &Transcript) -> Vec<Row> {
    let timeline = project(t, &ProjectOptions::default(), None, None);
    let mut view = ViewStates::default();
    view.observe(&timeline);
    timeline.rows(&view)
}

fn text_of(t: &Transcript, row: &Row) -> String {
    let parts = match &row.kind {
        RowKind::User { parts, .. } => parts,
        RowKind::Assistant(a) => &a.parts,
        other => panic!("no text in {other:?}"),
    };
    parts
        .iter()
        .filter_map(|p| resolve_part(t, &p.part))
        .map(|p| p.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn header(rows: &[Row]) -> (&HeaderStatus, String) {
    let has_activity = rows.iter().any(|r| matches!(r.kind, RowKind::Rail { .. }));
    rows.iter()
        .find_map(|r| match &r.kind {
            RowKind::Header { status, .. } => {
                Some((status, status.label(has_activity).unwrap_or_default()))
            }
            _ => None,
        })
        .expect("header row")
}

#[test]
fn markdown_fixture_has_a_user_row_a_worked_for_header_and_an_assistant_text_row() {
    let (store, sid) = detail_store("markdown");
    let t = store.transcript(&sid).unwrap();
    let rows = rows_of(t);
    let kinds: Vec<&str> = rows
        .iter()
        .map(|r| match r.kind {
            RowKind::User { .. } => "user",
            RowKind::Header { .. } => "header",
            RowKind::Assistant(_) => "assistant",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["user", "header", "assistant"]);
    assert_eq!(
        text_of(t, &rows[0]),
        "markdown Summarise the billing client review."
    );
    // The detail has no `durationMs`: last assistant created - user created.
    let (_, label) = header(&rows);
    assert_eq!(label, "Worked for 2.7s");
    let RowKind::Assistant(a) = &rows[2].kind else {
        unreachable!()
    };
    assert!(a.error.is_none());
    assert!(a.footer.is_some(), "settled reply shows its footer");
    assert!(text_of(t, &rows[2]).starts_with("# Release checklist"));
    // Keys are unique and stable for the virtual list.
    let again = rows_of(t);
    assert_eq!(
        rows.iter().map(|r| &r.key).collect::<Vec<_>>(),
        again.iter().map(|r| &r.key).collect::<Vec<_>>()
    );
}

#[test]
fn tools_fixture_labels_each_tool_row() {
    let (store, sid) = detail_store("tools");
    let t = store.transcript(&sid).unwrap();
    let timeline = project(t, &ProjectOptions::default(), None, None);
    let mut view = ViewStates::default();
    view.observe(&timeline);
    // A settled turn starts closed; open it like a click on the header.
    let turn_id = timeline.turns()[0].turn_id.clone();
    view.turns.get_mut(&turn_id).unwrap().disclosure.toggle();
    let rows = timeline.rows(&view);
    let items = rows
        .iter()
        .find_map(|r| match &r.kind {
            RowKind::Rail {
                open: true, items, ..
            } => Some(items),
            _ => None,
        })
        .expect("open rail");
    let labels: Vec<&str> = items
        .iter()
        .filter_map(|i| match i {
            RailItem::Tool { view, .. } => Some(view.display_name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        labels,
        ["Shell command", "Read file", "Write file", "Edit file"]
    );
    let (status, label) = header(&rows);
    assert!(label.starts_with("Worked for "), "{label}");
    assert_eq!(
        status.summary_text(),
        " · 1 file read · 1 file edited · 1 command"
    );
    assert_eq!(status.failure_text(), None);
    let answer = rows
        .iter()
        .rev()
        .find(|r| matches!(r.kind, RowKind::Assistant(_)))
        .unwrap();
    assert!(text_of(t, answer).starts_with("Done: I listed the project"));
}

#[test]
fn error_fixture_shows_the_provider_error_and_the_retried_state() {
    let (store, sid) = detail_store("error");
    let t = store.transcript(&sid).unwrap();
    let timeline = project(t, &ProjectOptions::default(), None, None);
    let turn = &timeline.turns()[0];
    assert_eq!(turn.assistants.len(), 4);
    assert!(
        turn.stream.retried,
        "four attempts mark the turn as retried"
    );
    let rows = rows_of(t);
    let errors: Vec<&str> = rows
        .iter()
        .filter_map(|r| match &r.kind {
            RowKind::Assistant(a) => a.error.as_ref().map(|e| e.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(!errors.is_empty());
    for error in errors {
        assert_eq!(
            error,
            "Failed to send message with error:\n`Provider returned 529: overloaded`"
        );
    }
    let last = rows.iter().rev().find_map(|r| match &r.kind {
        RowKind::Assistant(a) => Some(a),
        _ => None,
    });
    let last = last.expect("assistant row");
    assert!(!last.working);
    assert!(
        last.footer.is_some(),
        "a settled error still gets its footer"
    );
}

fn frames(name: &str) -> Vec<String> {
    let raw =
        std::fs::read_to_string(fixtures().join(format!("{name}.events.jsonl"))).expect("events");
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let record: Value = serde_json::from_str(l).expect("record");
            record["data"].as_str().expect("data").to_owned()
        })
        .collect()
}

/// Replays the live frames; after each one the cached timeline must equal a
/// fresh projection, and streaming text must not re-hydrate settled turns.
#[test]
fn incremental_cache_matches_a_full_rebuild_through_every_recorded_stream() {
    for name in ["markdown", "thinking", "tools", "error", "long"] {
        let r = rest(name);
        let create: SessionDetailResponse =
            serde_json::from_value(r["create"].clone()).expect("create");
        let mut store = Store::with_clock(|| 1_797_699_900_000.0);
        store.apply_detail(&create).expect("create");
        let sid = create.session.id.clone();
        let options = ProjectOptions::default();
        let mut cache = TimelineCache::new();
        cache.update(store.transcript(&sid).unwrap(), &options, Dirty::All);
        let mut frames_seen = 0;
        for line in frames(name) {
            let changes = store.apply(&parse_line(&line).expect("frame"));
            assert!(
                matches!(changes.outcome, Outcome::Applied | Outcome::Duplicate),
                "{name}"
            );
            let Some(change) = changes.session(&sid) else {
                continue;
            };
            frames_seen += 1;
            let t = store.transcript(&sid).unwrap();
            let cached = cache.update(t, &options, Dirty::from(change));
            let fresh = project(t, &options, None, None);
            assert_eq!(
                cached.turns(),
                fresh.turns(),
                "{name}: turns after frame {frames_seen}"
            );
            let mut view = ViewStates::default();
            view.observe(&fresh);
            assert_eq!(
                cached.rows(&view),
                fresh.rows(&view),
                "{name}: rows after frame {frames_seen}"
            );
        }
        assert!(frames_seen > 0, "{name}: no frames touched the session");
    }
}

#[test]
fn an_unchanged_session_reuses_its_turn_and_a_dirty_index_rehydrates_it() {
    let (store, sid) = detail_store("tools");
    let options = ProjectOptions::default();
    let mut cache = TimelineCache::new();
    let t = store.transcript(&sid).unwrap();
    let before = cache.update(t, &options, Dirty::All).turns().to_vec();
    assert_eq!(before.len(), 1);
    // Nothing changed: the one turn is reused, nothing re-hydrates.
    cache.update(store.transcript(&sid).unwrap(), &options, Dirty::Session);
    assert_eq!(cache.last_hydrated, 0);
    assert!(std::sync::Arc::ptr_eq(
        &cache.timeline().unwrap().turns()[0],
        &before[0]
    ));
    // A dirty index inside the turn re-hydrates it.
    let len = store.transcript(&sid).unwrap().messages().len();
    cache.update(
        store.transcript(&sid).unwrap(),
        &options,
        Dirty::From(len - 1),
    );
    assert_eq!(cache.last_hydrated, 1);
}
