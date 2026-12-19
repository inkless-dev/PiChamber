//! Port of `lib/turns/projectTurnRecords.test.ts` (retry and compaction
//! overlays, grouping, reuse, hidden-user merging, summaries, notices).

mod common;

use std::borrow::Cow;
use std::sync::Arc;

use common::*;
use pc_protocol::model::CompactionInfo;
use pc_protocol::{CompactionPhase, CompactionReason, ToolState};
use pc_timeline::activity::ActivityKind;
use pc_timeline::entry::{Entry, EntryError, EntryPart, EntryRole};
use pc_timeline::overlay::{apply_compaction, apply_notices, apply_retry};
use pc_timeline::turns::{Reuse, StreamPhase, TurnOptions, TurnProjection, project_turns};

fn project(entries: &[Entry<'_>]) -> TurnProjection {
    project_turns(entries, ts_defaults(), "/work", Reuse::default())
}

fn project_with(entries: &[Entry<'_>], options: TurnOptions) -> TurnProjection {
    project_turns(entries, options, "/work", Reuse::default())
}

fn reproject(
    entries: &[Entry<'_>],
    previous: &TurnProjection,
    dirty_from: Option<usize>,
) -> TurnProjection {
    project_turns(
        entries,
        ts_defaults(),
        "/work",
        Reuse {
            previous: Some(previous),
            dirty_from,
        },
    )
}

fn assistant_ids(p: &TurnProjection, turn: usize) -> Vec<&str> {
    p.turns[turn]
        .assistants
        .iter()
        .map(|a| a.id.as_str())
        .collect()
}

fn compaction(phase: CompactionPhase) -> CompactionInfo {
    serde_json::from_value(serde_json::json!({"phase": phase.as_str()})).expect("compaction")
}

fn summary_text<'a>(p: &TurnProjection, entries: &'a [Entry<'a>]) -> Option<&'a str> {
    let s = p.turns[0].summary.as_ref()?;
    let e = entries.iter().find(|e| e.id == s.message_id)?;
    e.parts()
        .find(|part| part.slot == s.part.slot)
        .map(|part| part.text)
}

// applyRetryOverlay

#[test]
fn replaces_a_terminal_assistant_error_with_live_retry_information() {
    let mut a = assistant("a1", "u1", 2.0);
    a.error = Some(EntryError::Assistant {
        code: "ASSISTANT_ERROR",
        message: Some("provider failed"),
    });
    let mut entries = vec![user("u1", 1.0), a];
    apply_retry(
        &mut entries,
        "ses_1",
        Cow::Borrowed("Retrying provider request"),
        3.0,
    );
    match &entries[1].error {
        Some(EntryError::Retry { message }) => assert_eq!(message, "Retrying provider request"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn attaches_a_synthetic_retry_notice_to_the_latest_user_turn() {
    let mut entries = vec![user("u1", 1.0)];
    apply_retry(
        &mut entries,
        "ses_1",
        Cow::Borrowed("Retrying provider request"),
        3.0,
    );
    assert_eq!(entries[1].parent_id, Some("u1"));
    assert_eq!(
        assistant_ids(&project(&entries), 0),
        ["synthetic_retry_notice_ses_1"]
    );
}

// applyCompactionOverlay

#[test]
fn attaches_active_automatic_compaction_feedback_to_the_latest_turn() {
    let mut info = compaction(CompactionPhase::Running);
    info.reason = Some(CompactionReason::Threshold);
    info.started_at = Some(3.0);
    let mut entries = vec![user("u1", 1.0), assistant("a1", "u1", 2.0)];
    apply_compaction(&mut entries, "ses_1", &info);
    match &entries[1].error {
        Some(EntryError::Compaction(c)) => {
            assert_eq!(c.phase, CompactionPhase::Running);
            assert_eq!(c.reason, Some(CompactionReason::Threshold));
            assert_eq!(c.started_at, Some(3.0));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn keeps_completed_feedback_on_the_turn_that_was_compacted() {
    let mut info = compaction(CompactionPhase::Completed);
    info.completed_at = Some(3.0);
    let mut entries = vec![
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        user("u2", 4.0),
        assistant("a2", "u2", 5.0),
    ];
    apply_compaction(&mut entries, "ses_1", &info);
    assert!(matches!(entries[1].error, Some(EntryError::Compaction(_))));
    assert!(entries[3].error.is_none());
}

#[test]
fn creates_a_notice_when_compaction_starts_before_an_assistant_exists() {
    let mut info = compaction(CompactionPhase::Completed);
    info.reason = Some(CompactionReason::Manual);
    info.completed_at = Some(3.0);
    let mut entries = vec![user("u1", 1.0)];
    apply_compaction(&mut entries, "ses_1", &info);
    assert_eq!(entries[1].id, "synthetic_compaction_notice_ses_1");
    assert_eq!(
        assistant_ids(&project(&entries), 0),
        ["synthetic_compaction_notice_ses_1"]
    );
}

// projectTurnRecords

#[test]
fn groups_assistant_replies_under_their_parent_user_turn() {
    let entries = [user("u1", 1.0), assistant("a1", "u1", 2.0)];
    let p = project(&entries);
    assert_eq!(p.turns.len(), 1);
    assert_eq!(p.turns[0].turn_id, "u1");
    assert_eq!(assistant_ids(&p, 0), ["a1"]);
    assert!(p.ungrouped.is_empty());
}

#[test]
fn settles_the_prior_turn_when_a_steer_starts_a_new_user_turn() {
    let entries = [
        user("u1", 1_000.0),
        assistant("a1", "u1", 2_000.0),
        user("u2", 3_000.0),
    ];
    let p = project(&entries);
    assert_eq!(p.turns.len(), 2);
    let s = p.turns[0].stream;
    assert_eq!(s.phase, StreamPhase::Steered);
    assert!(!s.retried);
    assert_eq!(s.started_at, Some(1_000.0));
    assert_eq!(s.completed_at, Some(3_000.0));
    assert_eq!(s.duration_ms, Some(2_000.0));
    assert!(!p.turns[0].is_steering());
    assert_eq!(p.turns[1].turn_id, "u2");
    assert!(p.turns[1].is_steering());
}

#[test]
fn keeps_out_of_order_assistant_replies_attached_to_their_parent_user_turn() {
    let entries = [
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        assistant("a2", "u2", 4.0),
        user("u2", 3.0),
    ];
    let p = project(&entries);
    assert_eq!(p.turns.len(), 2);
    assert_eq!(assistant_ids(&p, 0), ["a1"]);
    assert_eq!(p.turns[1].turn_id, "u2");
    assert_eq!(assistant_ids(&p, 1), ["a2"]);
    assert!(p.ungrouped.is_empty());
}

#[test]
fn does_not_render_assistant_replies_while_their_parent_user_turn_is_missing() {
    let entries = [
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        assistant("a2", "u2", 4.0),
    ];
    let p = project(&entries);
    assert_eq!(p.turns.len(), 1);
    assert_eq!(assistant_ids(&p, 0), ["a1"]);
    assert!(!p.is_ungrouped(&entries, "a2"));
    assert!(!p.message_turn.contains_key("a2"));
}

#[test]
fn does_not_render_orphan_assistant_messages_as_standalone_ungrouped_entries() {
    let entries = [assistant("a1", "missing-user", 1.0)];
    let p = project(&entries);
    assert!(p.turns.is_empty());
    assert!(!p.is_ungrouped(&entries, "a1"));
    assert!(!p.message_turn.contains_key("a1"));
}

#[test]
fn keeps_non_assistant_orphan_messages_available_as_ungrouped_entries() {
    let entries = [entry("s1", EntryRole::Other, None, 1.0)];
    let p = project(&entries);
    assert!(p.turns.is_empty());
    assert!(p.is_ungrouped(&entries, "s1"));
}

#[test]
fn reuses_unchanged_turn_records_from_the_previous_projection() {
    let initial_entries = indexed(vec![
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        assistant("a2", "u2", 4.0),
    ]);
    let initial = project(&initial_entries);
    let parts = [EntryPart::text("p", 0, "stream update")];
    let next_entries = indexed(vec![
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        with_parts(assistant("a2", "u2", 4.0), &parts),
    ]);
    let next = reproject(&next_entries, &initial, Some(3));
    assert!(Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
    assert!(!Arc::ptr_eq(&next.turns[1], &initial.turns[1]));
    assert_eq!(next.reused, 1);
}

#[test]
fn a_text_delta_rehydrates_only_the_dirty_turn_even_with_equal_signatures() {
    // Text growth keeps every signature input; `dirty_from` decides.
    let entries = indexed(vec![
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        assistant("a2", "u2", 4.0),
    ]);
    let initial = project(&entries);
    let next = reproject(&entries, &initial, Some(3));
    assert!(Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
    assert!(!Arc::ptr_eq(&next.turns[1], &initial.turns[1]));
}

#[test]
fn hydrates_updated_turns_when_a_previous_projection_exists_but_no_turn_is_reusable() {
    let entries = indexed(vec![user("u1", 1.0), assistant("a1", "u1", 2.0)]);
    let initial = project(&entries);
    let bash = tool("bash", serde_json::json!({}), ToolState::Completed);
    let parts = [EntryPart::tool("tool_1", 0, &bash)];
    let updated = indexed(vec![
        user("u1", 1.0),
        with_parts(assistant("a1", "u1", 2.0), &parts),
    ]);
    let next = reproject(&updated, &initial, Some(1));
    assert_eq!(next.turns.len(), 1);
    assert!(!Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
    assert!(next.turns[0].has_tools);
    assert_eq!(next.turns[0].activity.len(), 1);
    assert_eq!(next.turns[0].stream.phase, StreamPhase::Streaming);
    assert!(!next.turns[0].stream.retried);
}

#[test]
fn reuses_the_whole_turns_array_when_every_turn_is_unchanged() {
    let entries = indexed(vec![user("u1", 1.0), assistant("a1", "u1", 2.0)]);
    let initial = project(&entries);
    let next = reproject(&entries, &initial, None);
    assert_eq!(next.reused, next.turns.len());
    assert!(Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
}

#[test]
fn merges_turns_started_by_hidden_user_messages_when_merging_is_enabled() {
    let prompt = [EntryPart::text("p1", 0, "visible prompt")];
    let entries = [
        with_parts(user("u1", 1.0), &prompt),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        assistant("a2", "u2", 4.0),
    ];
    let p = project_with(&entries, TurnOptions::default());
    assert_eq!(p.turns.len(), 1);
    assert_eq!(p.turns[0].turn_id, "u1");
    assert_eq!(assistant_ids(&p, 0), ["a1", "a2"]);
    assert!(!p.is_ungrouped(&entries, "u2"));
}

#[test]
fn keeps_hidden_user_messages_as_separate_turns_when_merging_is_disabled() {
    let entries = [
        user("u1", 1.0),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        assistant("a2", "u2", 4.0),
    ];
    let p = project(&entries);
    assert_eq!(p.turns.len(), 2);
    assert_eq!(p.turns[1].turn_id, "u2");
}

#[test]
fn does_not_merge_a_hidden_user_message_when_there_is_no_previous_turn() {
    let entries = [user("u1", 1.0), assistant("a1", "u1", 2.0)];
    let p = project_with(&entries, TurnOptions::default());
    assert_eq!(p.turns.len(), 1);
    assert_eq!(p.turns[0].turn_id, "u1");
    assert_eq!(assistant_ids(&p, 0), ["a1"]);
}

#[test]
fn chains_merges_across_consecutive_hidden_user_messages() {
    let prompt = [EntryPart::text("p1", 0, "visible prompt")];
    let entries = [
        with_parts(user("u1", 1.0), &prompt),
        assistant("a1", "u1", 2.0),
        user("u2", 3.0),
        assistant("a2", "u2", 4.0),
        user("u3", 5.0),
        assistant("a3", "u3", 6.0),
    ];
    let p = project_with(&entries, TurnOptions::default());
    assert_eq!(p.turns.len(), 1);
    assert_eq!(assistant_ids(&p, 0), ["a1", "a2", "a3"]);
}

#[test]
fn keeps_compaction_summary_text_out_of_activity_for_live_turn_projection() {
    let prompt = [EntryPart::text("p1", 0, "prompt")];
    let summary = [EntryPart::text("cp1", 0, "compacted context summary")];
    let answer = [EntryPart::text("ap1", 0, "final answer")];
    let mut compacted = done(with_parts(assistant("a1", "u1", 2.0), &summary), 2.0);
    compacted.compaction_summary = true;
    let entries = [
        with_parts(user("u1", 1.0), &prompt),
        compacted,
        done(with_parts(assistant("a2", "u1", 3.0), &answer), 3.0),
    ];
    let p = project(&entries);
    assert_eq!(summary_text(&p, &entries), Some("final answer"));
    assert!(!p.turns[0].activity.iter().any(|a| a.message_id == "a1"));
    assert!(!p.turns[0].activity.iter().any(|a| a.message_id == "a2"));
}

#[test]
fn preserves_model_answer_as_turn_summary_without_folding_assistant_text_into_activity() {
    let prompt = [EntryPart::text("p1", 0, "run tool and answer")];
    let read = tool("read", serde_json::json!({}), ToolState::Completed);
    let with_tool = [
        EntryPart::tool("tp1", 0, &read),
        EntryPart::text("jp1", 1, "reading file"),
    ];
    let answer = [EntryPart::text("ap1", 0, "actual answer of the model")];
    let entries = [
        with_parts(user("u1", 1.0), &prompt),
        with_parts(assistant("a1", "u1", 2.0), &with_tool),
        with_parts(assistant("a2", "u1", 3.0), &answer),
    ];
    let p = project(&entries);
    let turn = &p.turns[0];
    assert_eq!(
        summary_text(&p, &entries),
        Some("actual answer of the model")
    );
    assert!(turn.activity.iter().any(|a| a.kind == ActivityKind::Tool));
    assert!(
        !turn
            .activity
            .iter()
            .any(|a| a.kind == ActivityKind::Justification)
    );
    assert!(!turn.activity.iter().any(|a| a.message_id == "a2"));
}

// projectTurnRecords extension notices

#[test]
fn a_notice_created_while_the_turn_runs_attaches_to_that_turn() {
    let notices = [notice("n1", 150.0)];
    let entries = apply_notices(
        vec![user("u1", 100.0), done(assistant("a1", "u1", 200.0), 300.0)],
        &notices,
    );
    let p = project(&entries);
    assert_eq!(p.turns.len(), 1);
    let ids: Vec<&str> = p.turns[0].notices.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["notice:n1"]);
    assert!(!p.is_ungrouped(&entries, "notice:n1"));
    assert_eq!(p.message_turn.get("notice:n1"), Some(&0));
}

#[test]
fn a_notice_created_after_the_turn_completed_stays_ungrouped() {
    let notices = [notice("n1", 400.0)];
    let entries = apply_notices(
        vec![
            user("u1", 100.0),
            done(assistant("a1", "u1", 200.0), 300.0),
            user("u2", 500.0),
        ],
        &notices,
    );
    let p = project(&entries);
    assert_eq!(p.turns.len(), 2);
    assert!(p.turns[0].notices.is_empty());
    assert!(p.turns[1].notices.is_empty());
    assert!(p.is_ungrouped(&entries, "notice:n1"));
}

#[test]
fn a_notice_attaches_while_the_turn_has_no_assistant_yet() {
    let notices = [notice("n1", 150.0)];
    let entries = apply_notices(vec![user("u1", 100.0)], &notices);
    let p = project(&entries);
    assert_eq!(p.turns.len(), 1);
    assert_eq!(p.turns[0].notices.len(), 1);
    assert!(!p.is_ungrouped(&entries, "notice:n1"));
}

#[test]
fn a_notice_before_any_user_message_stays_ungrouped() {
    let notices = [notice("n1", 50.0)];
    let entries = apply_notices(vec![user("u1", 100.0)], &notices);
    let p = project(&entries);
    assert_eq!(p.turns.len(), 1);
    assert!(p.turns[0].notices.is_empty());
    assert!(p.is_ungrouped(&entries, "notice:n1"));
}

#[test]
fn unchanged_inputs_reuse_the_same_turns_array_and_turn_objects() {
    let notices = [notice("n1", 150.0)];
    let entries = apply_notices(
        indexed(vec![
            user("u1", 100.0),
            done(assistant("a1", "u1", 200.0), 300.0),
        ]),
        &notices,
    );
    let initial = project(&entries);
    let next = reproject(&entries, &initial, None);
    assert!(Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
}

#[test]
fn adding_a_notice_to_a_turn_replaces_only_that_turn_object() {
    let base = || {
        indexed(vec![
            user("u1", 100.0),
            done(assistant("a1", "u1", 200.0), 300.0),
            user("u2", 400.0),
            done(assistant("a2", "u2", 500.0), 600.0),
        ])
    };
    let initial_entries = base();
    let initial = project(&initial_entries);
    assert!(initial.turns[1].notices.is_empty());
    let notices = [notice("n2", 450.0)];
    let entries = apply_notices(base(), &notices);
    let next = reproject(&entries, &initial, None);
    assert_eq!(next.turns.len(), 2);
    assert!(Arc::ptr_eq(&next.turns[0], &initial.turns[0]));
    assert!(!Arc::ptr_eq(&next.turns[1], &initial.turns[1]));
    assert_eq!(next.turns[1].notices[0].id, "notice:n2");
    assert!(!next.is_ungrouped(&entries, "notice:n2"));
}

#[test]
fn a_reused_turn_drops_notices_that_left_the_feed() {
    let base = || {
        indexed(vec![
            user("u1", 100.0),
            done(assistant("a1", "u1", 200.0), 300.0),
        ])
    };
    let notices = [notice("n1", 150.0)];
    let initial_entries = apply_notices(base(), &notices);
    let initial = project(&initial_entries);
    assert_eq!(initial.turns[0].notices.len(), 1);
    let entries = base();
    let next = reproject(&entries, &initial, None);
    assert!(next.turns[0].notices.is_empty());
    assert!(!next.message_turn.contains_key("notice:n1"));
}

// windowTurns.test.ts (the parent map rule)

#[test]
fn does_not_map_assistant_messages_without_a_parent_to_the_current_turn() {
    let mut orphan = assistant("a1", "u1", 2.0);
    orphan.parent_id = None;
    let entries = [user("u1", 1.0), orphan];
    let p = project(&entries);
    assert!(p.turns[0].assistants.is_empty());
    assert!(!p.message_turn.contains_key("a1"));
}

#[test]
fn incremental_update_does_not_map_assistant_messages_without_a_parent_to_the_current_turn() {
    let first = indexed(vec![user("u1", 1.0)]);
    let initial = project(&first);
    let mut orphan = assistant("a1", "u1", 2.0);
    orphan.parent_id = None;
    let entries = indexed(vec![user("u1", 1.0), orphan]);
    let next = reproject(&entries, &initial, Some(1));
    assert!(next.turns[0].assistants.is_empty());
    assert!(!next.message_turn.contains_key("a1"));
}

#[test]
fn maps_assistant_messages_to_their_parent_user_turn() {
    let entries = [user("u1", 1.0), assistant("a1", "u1", 2.0), user("u2", 3.0)];
    let p = project(&entries);
    assert_eq!(p.message_turn.get("a1"), Some(&0));
}
