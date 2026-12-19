//! Ports of `lib/turns/assistantWorkingState.test.ts`,
//! `lib/turns/placeTurnNotices.test.ts`, `lib/turns/foldHistoryTurns.test.ts`,
//! `components/turnActivityDisclosure.test.ts` and
//! `components/turnActivityModel.test.ts`, plus the `TurnDisclosure` and
//! `ExpandedTools` holders.

mod common;

use std::collections::HashSet;

use common::*;
use pc_timeline::activity::{ActivityKind, ActivityRecord};
use pc_timeline::disclosure::*;
use pc_timeline::entry::{EntryRole, Finish, PartRef, PartSlot};
use pc_timeline::notices::{NoticeAnchor, partition_notices, split_notices};
use pc_timeline::working::*;

// assistantWorkingState

#[test]
fn treats_stop_and_error_finishes_as_completed_even_without_time_completed() {
    let mut a1 = entry("a1", EntryRole::Assistant, None, 1.0);
    a1.finish = Some(Finish::Stop);
    let mut a2 = entry("a2", EntryRole::Assistant, None, 1.0);
    a2.finish = Some(Finish::Error);
    let a3 = entry("a3", EntryRole::Assistant, None, 1.0);
    assert!(a1.is_completed());
    assert!(a2.is_completed());
    assert!(!a3.is_completed());
}

#[test]
fn prefers_the_live_streaming_message_id_when_it_belongs_to_the_turn() {
    let assistants = [assistant("a1", "u", 1.0), assistant("a2", "u", 1.0)];
    assert_eq!(turn_streaming_entry(Some("a2"), &assistants), Some("a2"));
}

#[test]
fn falls_back_to_the_last_incomplete_assistant_not_a_completed_last_turn() {
    let assistants = [
        done(assistant("a1", "u", 1.0), 2.0),
        assistant("a2", "u", 1.0),
    ];
    assert_eq!(turn_streaming_entry(None, &assistants), Some("a2"));
    let settled = [done(assistant("a1", "u", 1.0), 2.0)];
    assert_eq!(turn_streaming_entry(None, &settled), None);
}

#[test]
fn suppresses_stale_working_state_while_the_runtime_connection_is_unavailable() {
    assert!(!is_session_assistant_working(Connection::Error, true, true));
    assert!(is_session_assistant_working(Connection::Ready, true, false));
}

#[test]
fn keeps_a_retry_notice_working_while_no_token_stream_is_active() {
    assert!(is_turn_assistant_working("a1", None, true, false));
}

#[test]
fn keeps_working_status_on_the_turn_that_owns_the_live_stream_after_a_steer() {
    let base = TurnWorkingInputs {
        session_working: true,
        active_streaming_id: Some("a1"),
        ..Default::default()
    };
    assert!(should_show_turn_working_status(TurnWorkingInputs {
        turn_in_active_stream: true,
        ..base
    }));
    assert!(!should_show_turn_working_status(TurnWorkingInputs {
        is_last_turn: true,
        ..base
    }));
    assert!(should_show_turn_working_status(TurnWorkingInputs {
        is_last_turn: true,
        steering: true,
        ..base
    }));
}

#[test]
fn pre_echo_window_suppresses_only_the_last_turn_fallback() {
    let busy = TurnWorkingInputs {
        session_working: true,
        ..Default::default()
    };
    assert!(!should_show_turn_working_status(TurnWorkingInputs {
        is_last_turn: true,
        awaiting_prompt_echo: true,
        ..busy
    }));
    assert!(should_show_turn_working_status(TurnWorkingInputs {
        turn_in_active_stream: true,
        active_streaming_id: Some("a1"),
        awaiting_prompt_echo: true,
        ..busy
    }));
    assert!(should_show_turn_working_status(TurnWorkingInputs {
        is_last_turn: true,
        active_streaming_id: Some("a1"),
        steering: true,
        ..busy
    }));
    assert!(should_show_turn_working_status(TurnWorkingInputs {
        is_last_turn: true,
        ..busy
    }));
}

#[test]
fn does_not_keep_a_completed_last_assistant_working_after_the_live_stream_ends() {
    assert!(is_turn_assistant_working("a1", Some("a1"), false, false));
    assert!(!is_turn_assistant_working("a1", None, false, false));
}

#[test]
fn separates_verified_live_work_from_last_observed_work_while_the_transport_is_uncertain() {
    let busy = |connection, transport| WorkingInputs {
        connection,
        transport,
        authoritative_working: true,
        pending_assistant: false,
        retained_stream: false,
    };
    assert_eq!(
        session_working(busy(Connection::Ready, Transport::Verified)),
        SessionWorking::Working
    );
    for connection in [
        Connection::Error,
        Connection::Unavailable,
        Connection::Loading,
    ] {
        assert_eq!(
            session_working(busy(connection, Transport::Verified)),
            SessionWorking::AwaitingRecovery
        );
    }
    assert_eq!(
        session_working(busy(Connection::Ready, Transport::Uncertain)),
        SessionWorking::AwaitingRecovery
    );
    assert_eq!(
        session_working(WorkingInputs {
            connection: Connection::Error,
            transport: Transport::Verified,
            authoritative_working: false,
            pending_assistant: false,
            retained_stream: true,
        }),
        SessionWorking::AwaitingRecovery
    );
}

#[test]
fn an_idle_session_is_neither_working_nor_awaiting_recovery_during_an_outage() {
    assert_eq!(
        session_working(WorkingInputs {
            connection: Connection::Error,
            transport: Transport::Uncertain,
            authoritative_working: false,
            pending_assistant: false,
            retained_stream: false,
        }),
        SessionWorking::Idle
    );
}

#[test]
fn holds_the_completion_footer_on_the_latest_assistant_while_awaiting_recovery() {
    assert!(is_turn_assistant_working("a1", None, false, true));
    assert!(!is_turn_assistant_working("a1", None, false, false));
}

// placeTurnNotices

fn anchor(id: &str, created_at: Option<f64>) -> NoticeAnchor<'_> {
    NoticeAnchor { id, created_at }
}

#[test]
fn a_notice_goes_before_the_first_anchor_created_at_or_after_it() {
    let split = split_notices(
        &[Some(150.0), Some(200.0), Some(250.0), Some(400.0)],
        &[
            anchor("a", Some(100.0)),
            anchor("b", Some(200.0)),
            anchor("c", Some(300.0)),
        ],
    );
    assert!(!split.before.contains_key("a"));
    assert_eq!(split.before["b"], [0, 1]);
    assert_eq!(split.before["c"], [2]);
    assert_eq!(split.trailing, [3]);
}

#[test]
fn anchors_without_a_created_time_take_no_notices() {
    let split = split_notices(
        &[Some(50.0)],
        &[anchor("a", None), anchor("b", Some(100.0))],
    );
    assert!(!split.before.contains_key("a"));
    assert_eq!(split.before["b"], [0]);
}

#[test]
fn with_no_anchors_every_notice_trails() {
    assert_eq!(split_notices(&[Some(50.0)], &[]).trailing, [0]);
}

/// Rail rows `t1` (message a1 @100) and `t2` (a2 @200); a3 @300.
const ACTIVITY_CREATED: [Option<f64>; 2] = [Some(100.0), Some(200.0)];

#[test]
fn a_closed_rail_hands_every_notice_to_the_response() {
    let p = partition_notices(&[Some(150.0)], ACTIVITY_CREATED, false, None);
    assert!(p.rail.is_empty());
    assert_eq!(p.response, [0]);
}

#[test]
fn an_open_rail_keeps_notices_up_to_the_last_tool_round_and_newer_ones_before_any_final_answer() {
    let p = partition_notices(&[Some(150.0), Some(250.0)], ACTIVITY_CREATED, true, None);
    assert_eq!(p.rail, [0, 1]);
    assert!(p.response.is_empty());
}

#[test]
fn a_notice_newer_than_a_started_final_answer_follows_it_in_the_response() {
    let p = partition_notices(
        &[Some(150.0), Some(250.0), Some(350.0)],
        ACTIVITY_CREATED,
        true,
        Some(300.0),
    );
    assert_eq!(p.rail, [0, 1]);
    assert_eq!(p.response, [2]);
}

// foldHistoryTurns

#[test]
fn keeps_the_most_recent_two_turns_expanded_in_a_long_history() {
    assert!(should_fold_history_turn(0, 10, 0));
    assert!(should_fold_history_turn(7, 10, 0));
    assert!(!should_fold_history_turn(
        10 - HISTORY_FOLD_KEEP_RECENT,
        10,
        0
    ));
    assert!(!should_fold_history_turn(9, 10, 0));
}

#[test]
fn reveals_the_two_turns_immediately_above_the_visible_window() {
    assert!(should_fold_history_turn(5, 10, HISTORY_FOLD_REVEAL_BATCH));
    assert!(!should_fold_history_turn(6, 10, HISTORY_FOLD_REVEAL_BATCH));
    assert!(!should_fold_history_turn(7, 10, HISTORY_FOLD_REVEAL_BATCH));
}

#[test]
fn does_not_fold_short_histories() {
    assert!(!should_fold_history_turn(0, HISTORY_FOLD_KEEP_RECENT, 0));
    assert!(!should_fold_history_turn(1, HISTORY_FOLD_KEEP_RECENT, 0));
}

#[test]
fn reveals_enough_older_turns_to_include_a_folded_turn() {
    assert_eq!(revealed_count_for_turn(7, 10), 1);
    assert_eq!(revealed_count_for_turn(0, 10), 8);
}

#[test]
fn loads_a_batch_without_passing_the_remaining_folded_turns() {
    assert_eq!(next_revealed_older_count(0, 8), HISTORY_FOLD_REVEAL_BATCH);
    assert_eq!(next_revealed_older_count(6, 1), 7);
}

// turnActivityDisclosure

#[test]
fn collapses_when_final_output_starts_even_after_a_manual_disclosure_change() {
    let out = resolve_disclosure(DisclosureInput {
        expanded: true,
        user_toggled: true,
        auto_collapsed: false,
        has_activity: true,
        live: true,
        has_final_text: true,
        previous_had_final_text: false,
        has_new_activity: false,
    });
    assert_eq!(
        out,
        DisclosureOutput {
            expanded: false,
            auto_collapsed: true,
            reset_user_toggle: true,
        }
    );
}

#[test]
fn reopens_for_later_activity_after_an_automatic_final_output_collapse() {
    let out = resolve_disclosure(DisclosureInput {
        expanded: false,
        user_toggled: false,
        auto_collapsed: true,
        has_activity: true,
        live: true,
        has_final_text: false,
        previous_had_final_text: true,
        has_new_activity: true,
    });
    assert_eq!(
        out,
        DisclosureOutput {
            expanded: true,
            auto_collapsed: false,
            reset_user_toggle: false,
        }
    );
}

#[test]
fn preserves_a_manual_reopen_after_final_output_has_already_started() {
    let out = resolve_disclosure(DisclosureInput {
        expanded: true,
        user_toggled: true,
        auto_collapsed: true,
        has_activity: true,
        live: true,
        has_final_text: true,
        previous_had_final_text: true,
        has_new_activity: false,
    });
    assert!(out.expanded);
}

#[test]
fn turn_disclosure_opens_while_live_and_collapses_when_the_answer_starts() {
    let facts = |count, final_text| RailFacts {
        activity_count: count,
        has_final_text: final_text,
        live: true,
    };
    let mut d = TurnDisclosure::new(facts(1, false));
    assert!(d.is_expanded());
    assert!(!d.observe(facts(2, false)));
    assert!(d.observe(facts(2, true)));
    assert!(!d.is_expanded());
    d.toggle();
    assert!(d.is_expanded());
    // A manual reopen survives later updates.
    assert!(!d.observe(facts(2, true)));
    assert!(d.is_expanded());
}

#[test]
fn a_settled_turn_starts_closed() {
    let d = TurnDisclosure::new(RailFacts {
        activity_count: 3,
        has_final_text: true,
        live: false,
    });
    assert!(!d.is_expanded());
}

// turnActivityModel

fn activity(id: &str, kind: ActivityKind) -> ActivityRecord {
    ActivityRecord {
        id: id.to_owned(),
        message_id: "m".to_owned(),
        part: PartRef {
            message_id: "m".to_owned(),
            slot: PartSlot::Index(0),
        },
        part_index: 0,
        kind,
        ended_at: None,
        tool: None,
    }
}

#[test]
fn keeps_the_newest_forty_tools_and_their_surrounding_order() {
    let mut activities = vec![
        activity("tool-0", ActivityKind::Tool),
        activity("reasoning-0", ActivityKind::Reasoning),
    ];
    activities.extend((1..=44).map(|i| activity(&format!("tool-{i}"), ActivityKind::Tool)));
    let (first, hidden) = visible_activity(&activities, INITIAL_VISIBLE_TOOL_COUNT);
    let visible = &activities[first..];
    assert_eq!(hidden, 5);
    assert_eq!(visible[0].id, "tool-5");
    assert_eq!(
        visible
            .iter()
            .filter(|a| a.kind == ActivityKind::Tool)
            .count(),
        40
    );
}

#[test]
fn does_not_slice_short_activity_lists() {
    let activities = [activity("tool-1", ActivityKind::Tool)];
    assert_eq!(
        visible_activity(&activities, INITIAL_VISIBLE_TOOL_COUNT),
        (0, 0)
    );
}

// chatToolExpansion cache bound

#[test]
fn expanded_tools_evicts_the_oldest_message_past_the_bound() {
    let mut cache = ExpandedTools::default();
    for i in 0..=EXPANDED_TOOLS_CACHE_MAX {
        cache.write(&format!("m{i}"), HashSet::from([format!("t{i}")]));
    }
    assert_eq!(cache.len(), EXPANDED_TOOLS_CACHE_MAX);
    assert!(cache.read("m0").is_empty());
    assert!(
        cache
            .read(&format!("m{EXPANDED_TOOLS_CACHE_MAX}"))
            .contains(&format!("t{EXPANDED_TOOLS_CACHE_MAX}"))
    );
}
