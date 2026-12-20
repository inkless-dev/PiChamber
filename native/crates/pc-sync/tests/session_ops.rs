//! Session operations (`apps/pi-session-store.ts` create / rename / archive /
//! remove / unarchiveForSend), send routing and queued steer / follow-up
//! sends.

mod common;

use common::*;
use pc_protocol::rest::{PromptResult, SessionListResponse};
use pc_protocol::{ErrorCode, SendKind};
use pc_sync::{
    FollowUpBehavior, Lifecycle, LoadError, Outcome, Rejected, SendOutcome, SendRequest, SendRoute,
    SendState, SessionOpRefused, Store,
};
use serde_json::{Value, json};

fn failure() -> LoadError {
    LoadError {
        code: None,
        message: "boom".into(),
        reason: None,
    }
}

fn row(id: &str, title: &str, archived: bool) -> Value {
    json!({
        "session": {"id": id, "directory": "/work", "title": title, "createdAt": 1, "updatedAt": 5, "archived": archived},
        "updatedAt": 5,
    })
}

fn list(rows: Vec<Value>) -> SessionListResponse {
    serde_json::from_value(json!({"sessions": rows, "streamEpoch": EPOCH})).expect("list")
}

fn resident(s: &mut Store) {
    let d = detail(0, json!([]), json!({"session": {"title": "Old"}}));
    s.apply_detail(&d).expect("detail");
}

fn title(s: &Store) -> Option<String> {
    s.catalog().get(SID).and_then(|e| e.title.clone())
}

fn archived(s: &Store) -> bool {
    s.catalog().get(SID).expect("row").archived
}

fn send(s: &mut Store, op: &str, text: &str, kind: SendKind) -> pc_sync::Changes {
    let (_, changes) = s
        .begin_send(SendRequest {
            session_id: SID.into(),
            text: text.into(),
            kind,
            operation_id: op.into(),
        })
        .expect("send");
    changes
}

fn accepted(op: &str) -> SendOutcome {
    SendOutcome::Accepted(PromptResult {
        accepted: true,
        message_id: format!("msg_{op}"),
        deduplicated: None,
    })
}

fn user_echo(seq: u64, id: &str, text: &str) -> pc_protocol::EventEnvelope {
    ev(
        "assistant.message.start",
        seq,
        json!({"messageId": id, "role": "user", "text": text, "startedAt": 60_000}),
    )
}

// ------------------------------------------------------------ create

fn created(id: &str) -> pc_protocol::rest::SessionDetailResponse {
    let mut d = detail(-1, json!([]), json!({"session": {"title": "New"}}));
    d.session.id = id.to_owned();
    d.session.directory = "/fresh".into();
    d
}

#[test]
fn a_created_session_is_resident_selected_and_known_by_directory() {
    let mut s = store();
    let changes = s.commit_created(&created("new-1"), true).expect("commit");
    assert!(changes.catalog_changed);
    assert_eq!(s.selected(), Some("new-1"));
    assert_eq!(s.hydration("new-1"), pc_sync::Hydration::Resident);
    assert!(
        s.transcript("new-1")
            .expect("resident")
            .messages()
            .is_empty()
    );
    assert_eq!(s.session_directory("new-1").as_deref(), Some("/fresh"));
    assert_eq!(s.catalog().directory("/fresh").len(), 1);
    assert!(s.catalog().known_directories().any(|d| d == "/fresh"));
    // A send can start at once: nothing to hydrate first.
    let (input, _) = s
        .begin_send(SendRequest {
            session_id: "new-1".into(),
            text: "hi".into(),
            kind: SendKind::Prompt,
            operation_id: "op".into(),
        })
        .expect("send");
    assert_eq!(input.session_id, "new-1");
}

#[test]
fn creating_without_select_keeps_the_selection() {
    let mut s = store();
    s.commit_created(&created("a"), true).unwrap();
    s.commit_created(&created("b"), false).unwrap();
    assert_eq!(s.selected(), Some("a"));
    assert!(s.catalog().get("b").is_some());
}

#[test]
fn a_created_row_survives_a_list_that_started_before_it_until_one_lists_it() {
    let mut s = store();
    s.begin_list("/fresh");
    s.commit_created(&created("new-1"), true).unwrap();
    // The in-flight list does not know the session yet.
    s.apply_list("/fresh", &list(vec![]));
    assert!(s.catalog().get("new-1").is_some());
    // A later list that has it settles the row ...
    let mut listed = row("new-1", "New", false);
    listed["session"]["directory"] = json!("/fresh");
    s.apply_list("/fresh", &list(vec![listed]));
    // ... after which omission means removal again.
    s.apply_list("/fresh", &list(vec![]));
    assert!(s.catalog().get("new-1").is_none());
}

#[test]
fn a_deleted_session_cannot_be_created_again() {
    let mut s = store();
    s.commit_deletion("new-1");
    assert_eq!(
        s.commit_created(&created("new-1"), true).unwrap_err(),
        Rejected::Tombstoned
    );
}

// ------------------------------------------------------------ rename

#[test]
fn rename_is_optimistic_and_success_keeps_it() {
    let mut s = store();
    resident(&mut s);
    let (ticket, changes) = s.begin_rename(SID, "  Fresh  ").unwrap();
    assert_eq!(ticket.title, "Fresh");
    assert!(changes.catalog_changed);
    assert_eq!(title(&s).as_deref(), Some("Fresh"));
    let changes = s.on_rename_result(&ticket, Ok(()));
    assert!(changes.is_empty());
    assert_eq!(title(&s).as_deref(), Some("Fresh"));
}

#[test]
fn a_failed_rename_restores_the_previous_title() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_rename(SID, "Fresh").unwrap();
    let changes = s.on_rename_result(&ticket, Err(failure()));
    assert!(changes.catalog_changed);
    assert_eq!(title(&s).as_deref(), Some("Old"));
}

#[test]
fn a_newer_authoritative_title_beats_the_rollback() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_rename(SID, "Mine").unwrap();
    // Another client (or the server) retitles while ours is in flight.
    apply(
        &mut s,
        &[ev("session.updated", 1, json!({"title": "Theirs"}))],
    );
    assert_eq!(title(&s).as_deref(), Some("Theirs"));
    let changes = s.on_rename_result(&ticket, Err(failure()));
    assert!(changes.is_empty());
    assert_eq!(title(&s).as_deref(), Some("Theirs"));
}

#[test]
fn the_echo_of_our_own_rename_settles_it_and_a_late_failure_changes_nothing() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_rename(SID, "Mine").unwrap();
    apply(
        &mut s,
        &[ev("session.updated", 1, json!({"title": "Mine"}))],
    );
    s.on_rename_result(&ticket, Err(failure()));
    assert_eq!(title(&s).as_deref(), Some("Mine"));
}

#[test]
fn an_older_failure_does_not_undo_a_newer_rename() {
    let mut s = store();
    resident(&mut s);
    let (first, _) = s.begin_rename(SID, "One").unwrap();
    let (second, _) = s.begin_rename(SID, "Two").unwrap();
    s.on_rename_result(&first, Err(failure()));
    assert_eq!(title(&s).as_deref(), Some("Two"));
    // The newest failing restores the title from before the first rename.
    s.on_rename_result(&second, Err(failure()));
    assert_eq!(title(&s).as_deref(), Some("Old"));
}

#[test]
fn a_list_that_started_before_the_rename_cannot_undo_it() {
    let mut s = store();
    resident(&mut s);
    s.begin_list("/work");
    let (ticket, _) = s.begin_rename(SID, "Mine").unwrap();
    s.apply_list("/work", &list(vec![row(SID, "Old", false)]));
    assert_eq!(title(&s).as_deref(), Some("Mine"));
    s.on_rename_result(&ticket, Ok(()));
    // Still protected after the request ended, until a newer list lands.
    s.begin_list("/work");
    s.apply_list("/work", &list(vec![row(SID, "Server", false)]));
    assert_eq!(title(&s).as_deref(), Some("Server"));
}

#[test]
fn a_list_that_started_after_the_rename_is_authoritative() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_rename(SID, "Mine").unwrap();
    s.begin_list("/work");
    s.apply_list("/work", &list(vec![row(SID, "Server", false)]));
    assert_eq!(title(&s).as_deref(), Some("Server"));
    s.on_rename_result(&ticket, Err(failure()));
    assert_eq!(title(&s).as_deref(), Some("Server"));
}

#[test]
fn a_fetched_detail_keeps_an_in_flight_rename() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_rename(SID, "Mine").unwrap();
    s.apply_detail(&detail(0, json!([]), json!({"session": {"title": "Old"}})))
        .unwrap();
    assert_eq!(title(&s).as_deref(), Some("Mine"));
    s.on_rename_result(&ticket, Err(failure()));
    assert_eq!(title(&s).as_deref(), Some("Old"));
}

#[test]
fn rename_refuses_blank_unknown_and_deleted() {
    let mut s = store();
    resident(&mut s);
    assert_eq!(
        s.begin_rename(SID, "   ").unwrap_err(),
        SessionOpRefused::InvalidTitle
    );
    assert_eq!(
        s.begin_rename("nope", "x").unwrap_err(),
        SessionOpRefused::Unknown
    );
    s.commit_deletion(SID);
    assert_eq!(
        s.begin_rename(SID, "x").unwrap_err(),
        SessionOpRefused::Deleted
    );
}

// ----------------------------------------------------------- archive

#[test]
fn archive_is_optimistic_and_a_failure_rolls_back() {
    let mut s = store();
    resident(&mut s);
    let before = s.catalog().get(SID).unwrap().updated_at;
    let (ticket, changes) = s.begin_archive(SID, true).unwrap();
    assert_eq!(ticket.directory.as_deref(), Some("/work"));
    assert!(changes.catalog_changed && archived(&s));
    assert_eq!(s.catalog().get(SID).unwrap().updated_at, before);
    let changes = s.on_archive_result(&ticket, Err(failure()));
    assert!(changes.catalog_changed && !archived(&s));
}

#[test]
fn an_archive_success_keeps_the_flag() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    assert!(s.on_archive_result(&ticket, Ok(())).is_empty());
    assert!(archived(&s));
}

#[test]
fn only_the_newest_archive_write_rolls_back() {
    let mut s = store();
    resident(&mut s);
    let (archive, _) = s.begin_archive(SID, true).unwrap();
    let (restore, _) = s.begin_archive(SID, false).unwrap();
    s.on_archive_result(&archive, Err(failure()));
    assert!(
        !archived(&s),
        "the older failure must not flip the newer write"
    );
    s.on_archive_result(&restore, Err(failure()));
    assert!(
        !archived(&s),
        "rolls back to the state before the first write"
    );
}

#[test]
fn a_list_started_before_the_archive_cannot_undo_it() {
    let mut s = store();
    resident(&mut s);
    s.begin_list("/work");
    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    s.apply_list("/work", &list(vec![row(SID, "Old", false)]));
    assert!(archived(&s));
    s.on_archive_result(&ticket, Ok(()));
    s.begin_list("/work");
    s.apply_list("/work", &list(vec![row(SID, "Old", false)]));
    assert!(!archived(&s));
}

#[test]
fn a_disagreeing_archive_event_wins_over_rollback_and_asks_for_a_relist() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    let changes = s.apply_event(&ev("session.archive", 1, json!({"archived": false})));
    assert_eq!(changes.relist_directories, vec!["/work".to_owned()]);
    s.on_archive_result(&ticket, Err(failure()));
    assert!(
        archived(&s),
        "the event, not our rollback, decides; the relist settles it"
    );
}

#[test]
fn a_send_to_an_archived_session_unarchives_it_and_a_rejection_puts_it_back() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    s.on_archive_result(&ticket, Ok(()));
    send(&mut s, "op-1", "hi", SendKind::Prompt);
    assert!(!archived(&s));
    s.on_send_result(
        "op-1",
        SendOutcome::Rejected {
            code: Some(ErrorCode::InvalidSession),
            message: "no".into(),
        },
    );
    assert!(archived(&s));
}

#[test]
fn an_accepted_send_keeps_the_session_unarchived_and_an_unconfirmed_one_relists() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    s.on_archive_result(&ticket, Ok(()));
    send(&mut s, "op-1", "hi", SendKind::Prompt);
    s.on_send_result("op-1", accepted("op-1"));
    assert!(!archived(&s));

    let (ticket, _) = s.begin_archive(SID, true).unwrap();
    s.on_archive_result(&ticket, Ok(()));
    send(&mut s, "op-2", "again", SendKind::Prompt);
    let changes = s.on_send_result(
        "op-2",
        SendOutcome::Unconfirmed {
            reason: "timeout".into(),
        },
    );
    assert_eq!(changes.relist_directories, vec!["/work".to_owned()]);
    assert!(!archived(&s), "the list decides, not a rollback");
}

// ------------------------------------------------------------ delete

#[test]
fn delete_hides_the_row_and_success_tombstones_it() {
    let mut s = store();
    resident(&mut s);
    s.select(Some(SID));
    let (ticket, changes) = s.begin_delete(SID).unwrap();
    assert!(changes.catalog_changed && s.is_deleting(SID));
    assert_eq!(ticket.directory.as_deref(), Some("/work"));
    assert!(s.catalog().directory("/work").is_empty());
    assert_eq!(s.catalog().entries().count(), 0);
    assert!(
        !s.is_deleted(SID),
        "the tombstone lands only when the server agrees"
    );

    let changes = s.on_delete_result(&ticket, Ok(()));
    assert_eq!(changes.deleted, vec![SID.to_owned()]);
    assert!(s.is_deleted(SID) && !s.is_deleting(SID));
    assert!(s.transcript(SID).is_none() && s.selected().is_none());
    // Nothing resurrects it.
    assert_eq!(
        s.apply_event(&ev("session.updated", 1, json!({"title": "x"})))
            .outcome,
        Outcome::Tombstoned
    );
}

#[test]
fn a_failed_delete_shows_the_row_again_untouched() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_delete(SID).unwrap();
    let changes = s.on_delete_result(&ticket, Err(failure()));
    assert!(changes.catalog_changed);
    assert!(!s.is_deleting(SID) && !s.is_deleted(SID));
    assert_eq!(s.catalog().directory("/work").len(), 1);
    assert!(s.transcript(SID).is_some());
    // A retry is allowed.
    assert!(s.begin_delete(SID).is_ok());
}

#[test]
fn a_delete_event_during_the_request_wins_over_a_late_failure() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_delete(SID).unwrap();
    s.apply_event(&ev("session.deleted", 1, json!({})));
    assert!(s.is_deleted(SID));
    let changes = s.on_delete_result(&ticket, Err(failure()));
    assert!(changes.is_empty());
    assert!(s.catalog().get(SID).is_none());
}

#[test]
fn a_hidden_row_stays_hidden_through_lists_and_a_second_delete_is_refused() {
    let mut s = store();
    resident(&mut s);
    let (ticket, _) = s.begin_delete(SID).unwrap();
    s.apply_list("/work", &list(vec![row(SID, "Old", false)]));
    assert!(s.catalog().directory("/work").is_empty());
    assert_eq!(s.begin_delete(SID).unwrap_err(), SessionOpRefused::Deleting);
    assert_eq!(
        s.begin_rename(SID, "x").unwrap_err(),
        SessionOpRefused::Deleting
    );
    s.on_delete_result(&ticket, Err(failure()));
    assert_eq!(s.catalog().directory("/work").len(), 1);
}

// ----------------------------------------------------------- routing

#[test]
fn composer_submit_routing_follows_react() {
    use SendRoute::{HoldInClientQueue, Send};
    let busy = Lifecycle::BUSY;
    let command = Lifecycle::Busy {
        command: Some("compact".into()),
    };
    let retry = Lifecycle::Retry(Default::default());
    for idle in [Lifecycle::Idle, Lifecycle::Error, Lifecycle::Interrupted] {
        for behavior in [FollowUpBehavior::Steer, FollowUpBehavior::Queue] {
            assert_eq!(
                pc_sync::route_submit(&idle, behavior),
                Send(SendKind::Prompt)
            );
        }
    }
    assert_eq!(
        pc_sync::route_submit(&busy, FollowUpBehavior::Steer),
        Send(SendKind::Steer)
    );
    assert_eq!(
        pc_sync::route_submit(&retry, FollowUpBehavior::Steer),
        Send(SendKind::Steer)
    );
    assert_eq!(
        pc_sync::route_submit(&busy, FollowUpBehavior::Queue),
        HoldInClientQueue
    );
    // A running extension command is never steered.
    assert_eq!(
        pc_sync::route_submit(&command, FollowUpBehavior::Steer),
        HoldInClientQueue
    );
    assert_eq!(FollowUpBehavior::default(), FollowUpBehavior::Queue);
    assert_eq!(pc_sync::send_now_kind(), SendKind::Steer);
    assert_eq!(pc_sync::queued_drain_kind(), SendKind::FollowUp);
}

#[test]
fn abort_is_offered_for_agent_turns_only_and_changes_no_local_state() {
    let mut s = store();
    resident(&mut s);
    assert!(!s.can_abort(SID));
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    assert!(s.can_abort(SID));
    apply(
        &mut s,
        &[ev(
            "session.lifecycle",
            2,
            json!({"state": "busy", "command": "compact"}),
        )],
    );
    assert!(!s.can_abort(SID));
    // The server's interruption settles the turn; the client flips nothing.
    apply(
        &mut s,
        &[ev("session.lifecycle", 3, json!({"state": "busy"}))],
    );
    apply(
        &mut s,
        &[ev(
            "session.interrupted",
            4,
            json!({"reason": "user-abort", "streaming": false}),
        )],
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Interrupted);
    assert!(!s.can_abort(SID));
}

// ------------------------------------------------- steer and follow-up

fn busy_session() -> Store {
    let mut s = store();
    resident(&mut s);
    apply(
        &mut s,
        &[ev("session.lifecycle", 1, json!({"state": "busy"}))],
    );
    s
}

#[test]
fn a_steer_while_busy_is_a_chip_not_a_row_and_the_echo_settles_it() {
    let mut s = busy_session();
    send(&mut s, "op-1", "actually do X", SendKind::Steer);
    assert!(t(&s).messages().is_empty(), "no row before the echo");
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    let chips = s.queued_chips(SID);
    assert_eq!((chips.steering, chips.follow_up), (1, 0));
    assert_eq!(chips.items[0].text, "actually do X");
    assert_eq!(chips.items[0].kind, SendKind::Steer);

    s.on_send_result("op-1", accepted("op-1"));
    // The server's depth event arrives: no double count.
    apply(
        &mut s,
        &[ev(
            "session.queue",
            2,
            json!({"steering": 1, "followUp": 0}),
        )],
    );
    assert_eq!(s.queued_chips(SID).steering, 1);

    apply(&mut s, &[user_echo(3, "user-sess-1-3", "actually do X")]);
    assert_eq!(t(&s).messages().len(), 1);
    assert_eq!(t(&s).messages()[0].id, "user-sess-1-3");
    assert!(s.outbox().is_empty());
    apply(
        &mut s,
        &[ev(
            "session.queue",
            4,
            json!({"steering": 0, "followUp": 0}),
        )],
    );
    let chips = s.queued_chips(SID);
    assert_eq!(
        (chips.steering, chips.follow_up, chips.items.len()),
        (0, 0, 0)
    );
}

#[test]
fn a_follow_up_waits_as_a_chip_until_its_turn_and_matches_the_right_echo() {
    let mut s = busy_session();
    send(&mut s, "op-1", "then run tests", SendKind::FollowUp);
    send(&mut s, "op-2", "then run tests", SendKind::FollowUp);
    s.on_send_result("op-1", accepted("op-1"));
    s.on_send_result("op-2", accepted("op-2"));
    assert_eq!(s.queued_chips(SID).follow_up, 2);
    assert!(t(&s).messages().is_empty());

    apply(&mut s, &[user_echo(2, "user-sess-1-2", "then run tests")]);
    let chips = s.queued_chips(SID);
    assert_eq!(chips.items.len(), 1);
    assert_eq!(
        chips.items[0].operation_id, "op-2",
        "the oldest send is echoed first"
    );
    assert_eq!(t(&s).messages().len(), 1);
}

#[test]
fn another_clients_queue_depth_shows_as_a_count_without_items() {
    let mut s = busy_session();
    apply(
        &mut s,
        &[ev(
            "session.queue",
            2,
            json!({"steering": 1, "followUp": 2}),
        )],
    );
    let chips = s.queued_chips(SID);
    assert_eq!((chips.steering, chips.follow_up), (1, 2));
    assert!(chips.items.is_empty());
}

#[test]
fn a_rejected_steer_does_not_turn_the_running_turn_into_an_error() {
    let mut s = busy_session();
    send(&mut s, "op-1", "x", SendKind::Steer);
    s.on_send_result(
        "op-1",
        SendOutcome::Rejected {
            code: None,
            message: "no".into(),
        },
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    assert!(matches!(s.outbox()[0].state, SendState::Failed { .. }));
    assert_eq!(
        s.queued_chips(SID).items.len(),
        0,
        "a failed send leaves the queue"
    );
    assert_eq!(s.dismiss_send("op-1").as_deref(), Some("x"));
}

#[test]
fn a_follow_up_that_finds_the_session_idle_raises_busy_and_a_rejection_errors_it() {
    let mut s = store();
    resident(&mut s);
    send(&mut s, "op-1", "x", SendKind::FollowUp);
    assert_eq!(*t(&s).lifecycle(), Lifecycle::BUSY);
    s.on_send_result(
        "op-1",
        SendOutcome::Rejected {
            code: None,
            message: "no".into(),
        },
    );
    assert_eq!(*t(&s).lifecycle(), Lifecycle::Error);
}

#[test]
fn an_unconfirmed_steer_stays_a_chip_and_a_hydration_does_not_invent_a_row() {
    let mut s = busy_session();
    send(&mut s, "op-1", "steer me", SendKind::Steer);
    s.on_send_result(
        "op-1",
        SendOutcome::Unconfirmed {
            reason: "timeout".into(),
        },
    );
    assert_eq!(s.queued_chips(SID).items.len(), 1);
    let (_, receipt) = s.receipt_request("op-1").unwrap();
    assert_eq!(receipt.kind, SendKind::Steer);
    s.apply_detail(&detail(
        1,
        json!([]),
        json!({"lifecycle": "busy", "isStreaming": true}),
    ))
    .unwrap();
    assert!(t(&s).messages().is_empty());
    assert_eq!(s.queued_chips(SID).items.len(), 1);
    // A hydration that already holds the echoed message settles it.
    let echoed = user("user-sess-1-3", "steer me", 60_000.0);
    s.apply_detail(&detail(
        3,
        json!([echoed]),
        json!({"lifecycle": "busy", "isStreaming": true}),
    ))
    .unwrap();
    assert_eq!(s.queued_chips(SID).items.len(), 0);
    assert_eq!(t(&s).messages().len(), 1);
}

/// `applyDetailMessageCount`: hydrating a listed session keeps its title when the
/// detail's record has none (the daemon's live record often omits it).
#[test]
fn detail_without_title_keeps_the_listed_title() {
    let mut s = store();
    s.apply_list("/work", &list(vec![row(SID, "Listed title", false)]));
    s.apply_detail(&detail(
        0,
        json!([]),
        json!({"session": {"messageCount": 3}}),
    ))
    .expect("detail");
    let entry = s.catalog().get(SID).expect("row");
    assert_eq!(entry.title.as_deref(), Some("Listed title"));
    assert_eq!(entry.message_count, Some(3));
}
