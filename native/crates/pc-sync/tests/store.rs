//! Store-level rules: reconnect cursors and epochs (`lib/pi/reconnect.test.ts`,
//! `snapshot.test.ts`), resync recovery, tombstones, eviction and send
//! reconciliation (`apps/pi-session-store.ts`).

mod common;

use common::*;
use pc_protocol::rest::{PromptResult, SendReceiptResult};
use pc_protocol::{ErrorCode, SendKind};
use pc_sync::{
    Delivery, Hydration, Lifecycle, LoadError, Outcome, Rejected, Role, SendOutcome, SendRefused,
    SendRequest, SendState, Store,
};
use serde_json::json;

fn resident(s: &mut Store, id: &str, last_sequence: i64) {
    let mut d = detail(last_sequence, json!([]), json!({}));
    d.session.id = id.to_owned();
    s.apply_detail(&d).expect("detail");
}

fn send(s: &mut Store, op: &str, text: &str) -> pc_sync::Changes {
    let (input, changes) = s
        .begin_send(SendRequest {
            session_id: SID.into(),
            text: text.into(),
            kind: SendKind::Prompt,
            operation_id: op.into(),
        })
        .expect("send");
    assert_eq!(input.message_id, Some(format!("msg_{op}")));
    assert_eq!(input.operation_id.as_deref(), Some(op));
    assert_eq!(input.stream_epoch, EPOCH);
    changes
}

fn accepted(op: &str) -> SendOutcome {
    SendOutcome::Accepted(PromptResult {
        accepted: true,
        message_id: format!("msg_{op}"),
        deduplicated: None,
    })
}

fn snapshot(seq: u64, extra: serde_json::Value) -> pc_protocol::EventEnvelope {
    let mut snap = json!({"sessionId": SID, "directory": "/work", "lastSequence": seq, "isStreaming": false, "lifecycle": "idle"});
    for (k, v) in extra.as_object().unwrap() {
        snap[k] = v.clone();
    }
    ev("session.snapshot", seq, json!({"snapshot": snap}))
}

// ------------------------------------------------------------ reconnect

#[test]
fn resumes_from_the_client_cursor_not_the_detail_head() {
    let mut s = store();
    resident(&mut s, SID, 5);
    apply(
        &mut s,
        &[ev_for(
            "other",
            "session.lifecycle",
            9,
            json!({"state": "idle"}),
        )],
    );
    // A later detail for SID with an older head does not pull the cursor back.
    resident(&mut s, SID, 3);
    let cursor = s.cursor_for_reconnect();
    assert_eq!(cursor.from_sequence, Some(9));
    assert_eq!(cursor.stream_epoch.as_deref(), Some(EPOCH));
    assert_eq!(s.cursor(SID), Some(5));
}

#[test]
fn no_cursor_before_an_epoch_is_established() {
    let s = Store::with_clock(|| 0.0);
    assert_eq!(s.cursor_for_reconnect(), Default::default());
}

#[test]
fn project_daemon_sessions_stay_out_of_the_main_cursor_and_pass_their_cursor_through() {
    let mut s = store();
    apply(
        &mut s,
        &[ev("session.lifecycle", 4, json!({"state": "idle"}))],
    );
    let mut project = ev_for(
        "proj-sess",
        "session.lifecycle",
        40,
        json!({"state": "busy"}),
    );
    project.stream = Some("proj-a".into());
    project.stream_epoch = Some("proj-epoch".into());
    project.cursor = Some("proj-a:40".into());
    assert_eq!(s.apply_event(&project).outcome, Outcome::Applied);
    let cursor = s.cursor_for_reconnect();
    assert_eq!(cursor.from_sequence, Some(4));
    assert_eq!(cursor.project_cursor.as_deref(), Some("proj-a:40"));
}

#[test]
fn a_read_only_detail_without_an_epoch_still_hydrates_and_keeps_the_main_cursor() {
    let mut s = store();
    apply(
        &mut s,
        &[ev_for(
            "other",
            "session.lifecycle",
            7,
            json!({"state": "idle"}),
        )],
    );
    let mut d = detail(
        -1,
        json!([user("u1", "hi", 1.0)]),
        json!({"readOnly": true}),
    );
    d.stream_epoch = None;
    s.apply_detail(&d).expect("read-only detail");
    assert_eq!(t(&s).messages().len(), 1);
    assert_eq!(s.cursor_for_reconnect().from_sequence, Some(7));
}

#[test]
fn a_detail_without_the_epoch_or_with_a_retired_one_is_rejected() {
    let mut s = store();
    let mut d = detail(3, json!([]), json!({}));
    d.stream_epoch = None;
    assert_eq!(s.apply_detail(&d), Err(Rejected::Unstamped));
    d.stream_epoch = Some("retired".into());
    assert!(matches!(
        s.apply_detail(&d),
        Err(Rejected::StaleEpoch { .. })
    ));
    assert!(s.transcript(SID).is_none());
}

#[test]
fn events_from_another_epoch_or_unstamped_are_rejected_untouched() {
    let mut s = store();
    let mut e = ev("session.lifecycle", 1, json!({"state": "busy"}));
    e.stream_epoch = Some("epoch-2".into());
    assert!(matches!(
        s.apply_event(&e).outcome,
        Outcome::ForeignEpoch { .. }
    ));
    e.stream_epoch = None;
    assert_eq!(s.apply_event(&e).outcome, Outcome::Unstamped);
    assert_eq!(s.cursor(SID), None);
    assert!(s.transcript(SID).is_none());
}

#[test]
fn draft_events_are_never_reduced() {
    let mut s = store();
    let mut e = ev("session.lifecycle", 1, json!({"state": "busy"}));
    e.draft = Some(true);
    assert_eq!(s.apply_event(&e).outcome, Outcome::Draft);
    assert_eq!(s.cursor(SID), None);
}

#[test]
fn a_new_epoch_resets_cursors_and_transcripts_but_keeps_sends_and_selection() {
    let mut s = store();
    resident(&mut s, SID, 50);
    resident(&mut s, "b", 60);
    s.select(Some(SID));
    send(&mut s, "op-1", "still here");
    let changes = s.on_epoch_changed("epoch-2");
    assert!(changes.resync);
    assert_eq!(changes.needs_rehydrate[0], SID, "selected first");
    assert_eq!(changes.needs_rehydrate.len(), 2);
    assert!(s.transcript(SID).is_none());
    assert_eq!(s.cursor_for_reconnect().from_sequence, None);
    assert_eq!(s.selected(), Some(SID));
    assert_eq!(s.outbox().len(), 1);
    assert!(matches!(s.outbox()[0].state, SendState::Unconfirmed { .. }));
    // The new daemon numbers from scratch; low sequences apply again.
    let mut e = ev("session.lifecycle", 1, json!({"state": "idle"}));
    e.stream_epoch = Some("epoch-2".into());
    assert_eq!(s.apply_event(&e).outcome, Outcome::Applied);
    // Re-hydration keeps the unechoed send on top.
    let mut d = detail(1, json!([user("u0", "earlier", 1.0)]), json!({}));
    d.stream_epoch = Some("epoch-2".into());
    s.apply_detail(&d).unwrap();
    let last = t(&s).messages().last().unwrap();
    assert_eq!(
        (last.delivery, last.text.as_str()),
        (Delivery::Optimistic, "still here")
    );
    // Same epoch again is a no-op.
    assert!(!s.on_epoch_changed("epoch-2").resync);
}

// -------------------------------------------------------- snapshot.test.ts

#[test]
fn snapshots_apply_only_when_strictly_newer_and_per_session() {
    let mut s = store();
    apply(&mut s, &[snapshot(5, json!({"lifecycle": "busy"}))]);
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    let version = t(&s).version();
    assert_eq!(
        s.apply_event(&snapshot(4, json!({}))).outcome,
        Outcome::Duplicate
    );
    assert_eq!(t(&s).version(), version);
    apply(
        &mut s,
        &[ev_for(
            "b",
            "session.lifecycle",
            2,
            json!({"state": "idle"}),
        )],
    );
    assert_eq!((s.cursor(SID), s.cursor("b")), (Some(5), Some(2)));
}

// ----------------------------------------------------------------- resync

#[test]
fn a_snapshot_asks_to_rehydrate_its_session_and_resync_widens_it() {
    let mut s = store();
    resident(&mut s, SID, 1);
    let changes = s.apply_event(&snapshot(2, json!({})));
    assert_eq!(changes.needs_rehydrate, [SID]);
    assert!(!changes.resync);

    for id in ["a", "b", "c"] {
        resident(&mut s, id, 1);
    }
    s.select(Some("c"));
    let changes = s.apply_event(&snapshot(3, json!({"resync": true})));
    assert!(changes.resync);
    assert_eq!(changes.needs_rehydrate.len(), 4);
    // Selected first, two in flight at most.
    let first = s.next_rehydrations();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0], "c");
    assert!(s.next_rehydrations().is_empty(), "both slots busy");
    // A failed fetch keeps the obligation and frees the slot.
    s.on_detail_failed(
        "c",
        LoadError {
            code: None,
            message: "offline".into(),
            reason: None,
        },
    );
    assert!(s.recovery_queue().contains(&"c".to_owned()));
    assert_eq!(s.next_rehydrations(), ["c"]);
    resident(&mut s, "c", 5);
    assert!(!s.recovery_queue().contains(&"c".to_owned()));
}

#[test]
fn a_failed_fetch_keeps_the_resident_transcript() {
    let mut s = store();
    s.apply_detail(&detail(3, json!([user("u1", "keep me", 1.0)]), json!({})))
        .unwrap();
    assert!(s.begin_hydrate(SID));
    assert!(!s.begin_hydrate(SID), "one load in flight");
    s.on_detail_failed(
        SID,
        LoadError {
            code: None,
            message: "500".into(),
            reason: None,
        },
    );
    assert!(matches!(s.hydration(SID), Hydration::Failed { .. }));
    assert_eq!(t(&s).messages()[0].text, "keep me");
    assert_eq!(s.cursor(SID), Some(3));
}

#[test]
fn an_event_after_a_failed_first_load_queues_a_restore() {
    let mut s = store();
    assert!(s.begin_hydrate(SID));
    s.on_detail_failed(
        SID,
        LoadError {
            code: None,
            message: "409".into(),
            reason: None,
        },
    );
    // An event lands while nothing is resident: a skeleton, and a restore the caller claims.
    let changes = s.apply_event(&ev("session.lifecycle", 2, json!({"state": "idle"})));
    assert_eq!(changes.needs_rehydrate, [SID]);
    assert!(s.transcript(SID).is_some_and(|t| t.messages().is_empty()));
    assert_eq!(s.next_rehydrations(), [SID]);
}

// ------------------------------------------------------------- tombstones

#[test]
fn a_deleted_session_cannot_be_resurrected() {
    let mut s = store();
    resident(&mut s, SID, 1);
    s.select(Some(SID));
    let changes = s.apply_event(&ev("session.deleted", 2, json!({})));
    assert_eq!(changes.deleted, [SID]);
    assert!(s.is_deleted(SID) && s.transcript(SID).is_none() && s.catalog().get(SID).is_none());
    assert_eq!(s.selected(), None);
    assert_eq!(
        s.apply_event(&ev("session.lifecycle", 3, json!({"state": "busy"})))
            .outcome,
        Outcome::Tombstoned
    );
    assert_eq!(
        s.apply_detail(&detail(9, json!([]), json!({}))),
        Err(Rejected::Tombstoned)
    );
    assert!(!s.select(Some(SID)));
    assert!(!s.begin_hydrate(SID));
    // Idempotent.
    assert!(s.commit_deletion(SID).deleted.is_empty());
}

#[test]
fn invalid_session_on_fetch_is_an_authoritative_deletion() {
    let mut s = store();
    resident(&mut s, SID, 1);
    let changes = s.on_detail_failed(
        SID,
        LoadError {
            code: Some(ErrorCode::InvalidSession),
            message: "gone".into(),
            reason: None,
        },
    );
    assert_eq!(changes.deleted, [SID]);
    assert!(s.is_deleted(SID));
}

#[test]
fn tombstones_are_capped_oldest_first() {
    let mut s = store();
    for i in 0..=pc_sync::MAX_TOMBSTONES {
        s.commit_deletion(&format!("s{i}"));
    }
    assert_eq!(s.tombstone_count(), pc_sync::MAX_TOMBSTONES);
    assert!(!s.is_deleted("s0"));
    assert!(s.is_deleted("s1") && s.is_deleted(&format!("s{}", pc_sync::MAX_TOMBSTONES)));
}

// --------------------------------------------------------------- eviction

#[test]
fn eviction_drops_the_longest_idle_and_protects_live_work() {
    let mut s = store();
    for i in 0..20 {
        resident(&mut s, &format!("s{i}"), 1);
    }
    resident(&mut s, SID, 1); // 21 residents
    s.select(Some("s0"));
    apply(
        &mut s,
        &[ev_for(
            "s1",
            "session.lifecycle",
            2,
            json!({"state": "busy"}),
        )],
    );
    apply(
        &mut s,
        &[ev_for(
            "s2",
            "session.lifecycle",
            2,
            json!({"state": "retry", "attempt": 1}),
        )],
    );
    apply(
        &mut s,
        &[ev_for(
            "s3",
            "session.input",
            2,
            json!({"pending": {"count": 1, "kind": "approval", "since": 1}}),
        )],
    );
    send(&mut s, "op-1", "hello"); // SID has a send in flight

    let changes = s.evict_idle();
    assert_eq!(changes.dropped.len(), 21 - pc_sync::EVICTION_SOFT_CAP);
    assert_eq!(s.resident_ids().count(), pc_sync::EVICTION_SOFT_CAP);
    for kept in ["s0", "s1", "s2", "s3", SID] {
        assert!(s.transcript(kept).is_some(), "{kept} must stay resident");
    }
    // Oldest unprotected go first: s4..s8.
    assert_eq!(
        changes
            .dropped
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["s4", "s5", "s6", "s7", "s8"]
    );
    // The cursor survives; an event for an evicted session asks for a restore.
    assert_eq!(s.cursor("s4"), Some(1));
    assert_eq!(
        s.apply_event(&ev_for(
            "s4",
            "session.lifecycle",
            1,
            json!({"state": "busy"})
        ))
        .outcome,
        Outcome::Duplicate
    );
    let changes = s.apply_event(&ev_for(
        "s4",
        "session.lifecycle",
        2,
        json!({"state": "busy"}),
    ));
    assert_eq!(changes.needs_rehydrate, ["s4"]);
    assert!(
        s.catalog().get("s4").is_some(),
        "catalog rows outlive eviction"
    );
}

// ------------------------------------------------------------------ sends

#[test]
fn a_send_needs_a_resident_transcript() {
    let mut s = store();
    let request = SendRequest {
        session_id: SID.into(),
        text: "x".into(),
        kind: SendKind::Prompt,
        operation_id: "op".into(),
    };
    assert_eq!(
        s.begin_send(request.clone()).unwrap_err(),
        SendRefused::NotResident
    );
    resident(&mut s, SID, 0);
    s.begin_send(request.clone()).unwrap();
    assert_eq!(
        s.begin_send(request).unwrap_err(),
        SendRefused::DuplicateOperation
    );
}

#[test]
fn the_optimistic_row_is_rekeyed_by_the_echo_and_keeps_its_row_key() {
    let mut s = store();
    resident(&mut s, SID, 0);
    let changes = send(&mut s, "op-1", "hello");
    assert!(changes.catalog_changed);
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    let row = &t(&s).messages()[0];
    assert_eq!(
        (row.id.as_str(), row.delivery),
        ("msg_op-1", Delivery::Optimistic)
    );
    s.on_send_result("op-1", accepted("op-1"));
    assert_eq!(s.outbox()[0].state, SendState::Accepted);

    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({"messageId": "user-sess-1-1", "role": "user", "text": "hello", "startedAt": 1000}),
        )],
    );
    let msgs = t(&s).messages();
    assert_eq!(msgs.len(), 1);
    assert_eq!(
        (
            msgs[0].id.as_str(),
            msgs[0].row_key.as_str(),
            msgs[0].delivery
        ),
        ("user-sess-1-1", "msg_op-1", Delivery::Confirmed)
    );
    assert!(s.outbox().is_empty());
}

#[test]
fn a_slash_command_waits_for_its_echo() {
    let mut s = store();
    resident(&mut s, SID, 0);
    send(&mut s, "op-1", "  /notice-test");
    assert!(t(&s).messages().is_empty(), "no row before the echo");
    s.on_send_result("op-1", accepted("op-1"));
    assert!(
        s.outbox().is_empty(),
        "an accepted command waits for nothing"
    );
    // A prompt template echoes its expanded text: one row, the server's.
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({"messageId": "user-sess-1-1", "role": "user", "text": "Review the diff.", "startedAt": 1000}),
        )],
    );
    let msgs = t(&s).messages();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].text, "Review the diff.");
}

#[test]
fn the_echo_gives_the_optimistic_row_its_files() {
    let mut s = store();
    resident(&mut s, SID, 0);
    send(&mut s, "op-1", "look at [image-1.png]");
    s.on_send_result("op-1", accepted("op-1"));
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({
                "messageId": "user-sess-1-1", "role": "user", "text": "look at [image-1.png]",
                "startedAt": 1000,
                "files": [{"type": "file", "id": "user-sess-1-1:image:1", "index": 1,
                           "mime": "image/png", "filename": "image.png", "url": "data:image/png;base64,AA=="}],
            }),
        )],
    );
    let row = &t(&s).messages()[0];
    assert_eq!(row.row_key, "msg_op-1");
    let files: Vec<_> = row
        .parts
        .iter()
        .filter_map(|p| match &p.body {
            pc_sync::PartBody::File(f) => f.filename.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(files, ["image.png"]);
}

#[test]
fn an_echo_before_the_post_reply_settles_the_send() {
    let mut s = store();
    resident(&mut s, SID, 0);
    send(&mut s, "op-1", "  spaced  ");
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({"messageId": "user-sess-1-1", "role": "user", "text": "spaced", "startedAt": 1000}),
        )],
    );
    // The echo proves acceptance: the send settles and leaves the outbox,
    // and the late POST reply is a no-op.
    assert!(s.outbox().is_empty());
    assert!(s.on_send_result("op-1", accepted("op-1")).is_empty());
    assert_eq!(
        t(&s)
            .messages()
            .iter()
            .filter(|m| m.role == Role::User)
            .count(),
        1
    );
}

#[test]
fn a_rejected_send_removes_its_row_and_an_unconfirmed_one_keeps_it() {
    let mut s = store();
    resident(&mut s, SID, 0);
    send(&mut s, "op-1", "nope");
    s.on_send_result(
        "op-1",
        SendOutcome::Rejected {
            code: None,
            message: "bad".into(),
        },
    );
    assert!(t(&s).messages().is_empty());
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Error);
    assert!(matches!(s.outbox()[0].state, SendState::Failed { .. }));
    assert_eq!(s.dismiss_send("op-1").as_deref(), Some("nope"));

    send(&mut s, "op-2", "maybe");
    s.on_send_result(
        "op-2",
        SendOutcome::Unconfirmed {
            reason: "timeout".into(),
        },
    );
    assert_eq!(t(&s).messages()[0].delivery, Delivery::Optimistic);
    let (session, receipt) = s.receipt_request("op-2").unwrap();
    assert_eq!(
        (session.as_str(), receipt.operation_id.as_str()),
        (SID, "op-2")
    );
    // Pending/unknown receipts change nothing; accepted resolves.
    assert!(
        s.on_send_receipt("op-2", &SendReceiptResult::Pending)
            .is_empty()
    );
    s.on_send_receipt(
        "op-2",
        &SendReceiptResult::Accepted {
            receipt: PromptResult {
                accepted: true,
                message_id: "msg_op-2".into(),
                deduplicated: None,
            },
        },
    );
    assert_eq!(s.outbox()[0].state, SendState::Accepted);
}

#[test]
fn hydration_before_the_echo_keeps_the_row_until_the_detail_holds_it() {
    let mut s = store();
    resident(&mut s, SID, 0);
    send(&mut s, "op-1", "hello");
    s.on_send_result("op-1", accepted("op-1"));
    // Stale detail: no user message yet. The row stays, and the turn stays busy.
    s.apply_detail(&detail(0, json!([]), json!({}))).unwrap();
    assert_eq!(t(&s).messages()[0].delivery, Delivery::Optimistic);
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    // A detail that holds the message claims the send.
    s.apply_detail(&detail(
        2,
        json!([user("e1", "hello", 50_000.0)]),
        json!({"isStreaming": true, "lifecycle": "busy"}),
    ))
    .unwrap();
    let users: Vec<_> = t(&s)
        .messages()
        .iter()
        .filter(|m| m.role == Role::User)
        .collect();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].id, "e1");
    assert!(s.outbox().is_empty());
}

#[test]
fn a_settled_detail_does_not_settle_a_turn_while_a_send_is_in_flight() {
    let mut s = store();
    resident(&mut s, SID, 3);
    send(&mut s, "op-1", "go");
    s.apply_detail(&detail(3, json!([]), json!({}))).unwrap();
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
}
