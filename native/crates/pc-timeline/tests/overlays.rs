//! Ports of `lib/turns/applyExtensionNoticeOverlay.test.ts`,
//! `lib/turns/applyBashExecutionOverlay.test.ts` and
//! `lib/turns/staticRenderEntries.test.ts`.
//!
//! Reference-identity cases ("returns the same array", "reuses the projected
//! entry") have no Rust counterpart: entries are borrowed views rebuilt per
//! projection and never copy notice or execution data. They are kept as the
//! equivalent value checks.

mod common;

use common::*;
use pc_protocol::NotifyLevel;
use pc_protocol::model::BashExecution;
use pc_timeline::entry::{Entry, EntryRole, EntrySource};
use pc_timeline::overlay::{apply_bash, apply_notices};
use pc_timeline::timeline::{Block, layout};
use pc_timeline::turns::{Reuse, project_turns};

fn ids(entries: &[Entry<'_>]) -> Vec<String> {
    entries.iter().map(owned_id).collect()
}

fn notice_ids(entries: &[Entry<'_>]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.is_notice())
        .map(owned_id)
        .collect()
}

fn leveled(id: &str, created: f64, level: NotifyLevel) -> pc_sync::Notice {
    pc_sync::Notice {
        level,
        ..notice(id, created)
    }
}

#[test]
fn returns_the_input_unchanged_when_there_are_no_notices() {
    let out = apply_notices(vec![user("u1", 100.0), user("a1", 200.0)], &[]);
    assert_eq!(ids(&out), ["u1", "a1"]);
}

#[test]
fn notices_newer_than_everything_append_at_the_end() {
    let notices = [notice("n1", 300.0)];
    let out = apply_notices(vec![user("u1", 100.0), user("a1", 200.0)], &notices);
    assert_eq!(ids(&out), ["u1", "a1", "notice:n1"]);
}

#[test]
fn notices_insert_after_the_last_message_at_or_before_their_created_time() {
    let notices = [notice("n1", 200.0), notice("n2", 350.0)];
    let out = apply_notices(
        vec![user("u1", 100.0), user("u2", 300.0), user("a2", 400.0)],
        &notices,
    );
    assert_eq!(ids(&out), ["u1", "notice:n1", "u2", "notice:n2", "a2"]);
}

#[test]
fn a_notice_older_than_every_message_inserts_at_the_front() {
    let notices = [notice("n1", 50.0)];
    let out = apply_notices(vec![user("u1", 100.0)], &notices);
    assert_eq!(ids(&out), ["notice:n1", "u1"]);
}

#[test]
fn notices_sort_by_daemon_clock_keeping_arrival_order_for_ties() {
    let notices = [
        notice("late", 300.0),
        notice("early", 50.0),
        leveled("tie-a", 150.0, NotifyLevel::Warning),
        leveled("tie-b", 150.0, NotifyLevel::Warning),
    ];
    let out = apply_notices(vec![user("u1", 100.0)], &notices);
    assert_eq!(
        notice_ids(&out),
        [
            "notice:early",
            "notice:tie-a",
            "notice:tie-b",
            "notice:late"
        ]
    );
}

#[test]
fn adjacent_info_notices_are_all_kept() {
    let notices = [notice("n1", 150.0), notice("n2", 160.0)];
    let out = apply_notices(vec![user("u1", 100.0)], &notices);
    assert_eq!(notice_ids(&out), ["notice:n1", "notice:n2"]);
}

#[test]
fn info_notices_separated_by_a_message_are_both_kept() {
    let notices = [notice("n1", 150.0), notice("n2", 250.0)];
    let out = apply_notices(vec![user("u1", 100.0), user("u2", 200.0)], &notices);
    assert_eq!(notice_ids(&out), ["notice:n1", "notice:n2"]);
}

#[test]
fn warnings_errors_and_adjacent_info_notices_are_all_kept_in_order() {
    let notices = [
        notice("i1", 150.0),
        leveled("w1", 151.0, NotifyLevel::Warning),
        notice("i2", 152.0),
        leveled("e1", 153.0, NotifyLevel::Error),
        leveled("e2", 154.0, NotifyLevel::Error),
    ];
    let out = apply_notices(vec![user("u1", 100.0)], &notices);
    assert_eq!(
        notice_ids(&out),
        [
            "notice:i1",
            "notice:w1",
            "notice:i2",
            "notice:e1",
            "notice:e2"
        ]
    );
}

#[test]
fn notice_entries_carry_the_notice_identity_level_and_clock() {
    let notices = [leveled("n1", 150.0, NotifyLevel::Warning)];
    let out = apply_notices(Vec::new(), &notices);
    assert_eq!(out.len(), 1);
    let e = &out[0];
    assert_eq!(e.role, EntryRole::Extension);
    assert_eq!(e.created_at, Some(150.0));
    assert_eq!(e.completed_at, Some(150.0));
    assert!(e.parts().next().is_none());
    match e.source {
        EntrySource::Notice(n) => {
            assert_eq!(n.message, "body-n1");
            assert_eq!(n.level, NotifyLevel::Warning);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn identical_inputs_produce_equal_output() {
    let notices = [
        notice("n1", 150.0),
        leveled("n2", 250.0, NotifyLevel::Error),
    ];
    let first = apply_notices(vec![user("u1", 100.0), user("a1", 200.0)], &notices);
    let second = apply_notices(vec![user("u1", 100.0), user("a1", 200.0)], &notices);
    assert_eq!(ids(&first), ids(&second));
}

// applyBashExecutionOverlay

fn execution() -> BashExecution {
    serde_json::from_value(serde_json::json!({
        "id": "bash-1", "command": "ls", "phase": "running", "startedAt": 5
    }))
    .expect("execution")
}

#[test]
fn returns_the_input_when_there_is_nothing_to_overlay() {
    let mut entries = vec![user("m1", 1.0)];
    apply_bash(&mut entries, &[]);
    assert_eq!(ids(&entries), ["m1"]);
}

#[test]
fn appends_live_executions_after_the_transcript_as_reserved_shell_rows() {
    let live = [execution()];
    let mut entries = vec![user("m1", 1.0), user("m2", 10.0)];
    apply_bash(&mut entries, &live);
    assert_eq!(ids(&entries), ["m1", "m2", "bash:bash-1"]);
    assert_eq!(entries[2].role, EntryRole::Extension);
    assert!(matches!(entries[2].source, EntrySource::Bash(e) if e.id == "bash-1"));
}

// buildStaticRenderEntries

fn blocks(entries: &[Entry<'_>]) -> Vec<String> {
    let projection = project_turns(entries, ts_defaults(), "/work", Reuse::default());
    let ungrouped_ids: Vec<String> = projection
        .ungrouped
        .iter()
        .map(|&i| owned_id(&entries[i]))
        .collect();
    layout(entries, &projection)
        .into_iter()
        .map(|b| match b {
            Block::Turn { index, tail } => {
                format!(
                    "turn:{}{}",
                    projection.turns[index].turn_id,
                    if tail { " (tail)" } else { "" }
                )
            }
            Block::Ungrouped(u) => format!("msg:{}", ungrouped_ids[u]),
        })
        .collect()
}

fn ext(id: &str) -> Entry<'_> {
    entry(id, EntryRole::Extension, None, 1.0)
}

#[test]
fn an_extension_message_after_the_only_tail_turn_renders_after_the_tail_not_at_the_top() {
    let entries = [user("u1", 1.0), assistant("a1", "u1", 1.0), ext("x1")];
    assert_eq!(blocks(&entries), ["turn:u1 (tail)", "msg:x1"]);
}

#[test]
fn messages_between_static_turns_stay_in_order_messages_after_the_tail_turn_trail_it() {
    let entries = [
        user("u1", 1.0),
        assistant("a1", "u1", 1.0),
        ext("x1"),
        user("u2", 1.0),
        assistant("a2", "u2", 1.0),
        ext("x2"),
    ];
    assert_eq!(
        blocks(&entries),
        ["turn:u1", "msg:x1", "turn:u2 (tail)", "msg:x2"]
    );
}

#[test]
fn with_no_turns_the_last_ungrouped_message_is_the_tail_and_is_not_duplicated() {
    let entries = [ext("x1"), ext("x2")];
    assert_eq!(blocks(&entries), ["msg:x1", "msg:x2"]);
}

#[test]
fn without_ungrouped_messages_only_turn_entries_are_returned() {
    let entries = [user("u1", 1.0), user("u2", 2.0)];
    assert_eq!(blocks(&entries), ["turn:u1", "turn:u2 (tail)"]);
}
