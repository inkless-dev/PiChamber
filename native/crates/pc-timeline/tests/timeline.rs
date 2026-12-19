//! End to end through a pc-sync `Store`: live state, overlays, shell rows,
//! history folding, the Show all agent responses option and incremental
//! updates from `Changes` (`turnProjectionCache.test.ts`,
//! `streamingTailEntry.test.ts` and `continuingMessageLiveStatus.test.ts`
//! in spirit; see README).

mod common;

use common::*;
use pc_timeline::timeline::Timeline;
use pc_timeline::{
    AgentResponses, BashStatus, BodyKind, Dirty, HeaderStatus, ProjectOptions, RowKind,
    SessionWorking, TimelineCache, Ungrouped, ViewStates, project,
};
use serde_json::json;

fn rows(timeline: &Timeline) -> Vec<pc_timeline::Row> {
    let mut view = ViewStates::default();
    view.observe(timeline);
    timeline.rows(&view)
}

fn header_label(rows: &[pc_timeline::Row]) -> Vec<String> {
    rows.iter()
        .filter_map(|r| match &r.kind {
            RowKind::Header { status, .. } => status.label(true),
            _ => None,
        })
        .collect()
}

fn settled_session() -> pc_sync::Store {
    store_with(&detail(
        json!([
            user_msg("u1", "first", 1_000.0),
            assistant_msg("a1", "u1", "one", 2_000.0, json!([]), json!({})),
            user_msg("u2", "second", 3_000.0),
            assistant_msg("a2", "u2", "two", 4_500.0, json!([]), json!({})),
        ]),
        json!({}),
    ))
}

#[test]
fn a_streaming_reply_marks_only_the_tail_turn_live_and_reuses_settled_turns() {
    let mut s = settled_session();
    let options = ProjectOptions::default();
    let mut cache = TimelineCache::new();
    cache.update(t(&s), &options, Dirty::All);
    let changes = apply(
        &mut s,
        &[
            ev("session.lifecycle", 1, json!({"state": "busy"})),
            ev(
                "assistant.message.start",
                2,
                json!({"messageId": "u3", "role": "user", "text": "third", "startedAt": 5_000}),
            ),
            ev(
                "assistant.message.start",
                3,
                json!({"messageId": "a3", "role": "assistant", "parentId": "u3", "startedAt": 5_100}),
            ),
            ev(
                "assistant.message.delta",
                4,
                json!({"messageId": "a3", "contentIndex": 0, "delta": "thinking about"}),
            ),
        ],
    );
    let change = changes.session(SID).expect("session change");
    let timeline = cache.update(t(&s), &options, Dirty::from(change));
    assert_eq!(timeline.working, SessionWorking::Working);
    assert_eq!(timeline.turns().len(), 3);
    assert_eq!(cache.last_hydrated, 1, "only the new turn hydrates");
    let timeline = cache.timeline().unwrap();
    assert_eq!(
        timeline.live.iter().map(|l| l.live).collect::<Vec<_>>(),
        [false, false, true]
    );
    let r = rows(timeline);
    assert_eq!(
        header_label(&r),
        ["Worked for 1.0s", "Worked for 1.5s", "Agent working"]
    );
    let live = r
        .iter()
        .find_map(|row| match &row.kind {
            RowKind::Assistant(a) if a.message_id == "a3" => Some(a),
            _ => None,
        })
        .expect("live reply row");
    assert!(live.working);
    assert!(
        live.footer.is_none(),
        "the footer waits for the reply to end"
    );

    // A further text delta re-hydrates the tail turn only.
    let changes = apply(
        &mut s,
        &[ev(
            "assistant.message.delta",
            5,
            json!({"messageId": "a3", "contentIndex": 0, "delta": " it"}),
        )],
    );
    cache.update(t(&s), &options, Dirty::from(changes.session(SID).unwrap()));
    assert_eq!(cache.last_hydrated, 1);
    assert_eq!(
        cache.timeline().unwrap().turns(),
        project(t(&s), &options, None, None).turns()
    );
}

#[test]
fn a_retrying_session_keeps_the_reply_working_with_a_retry_banner() {
    let mut s = settled_session();
    apply(
        &mut s,
        &[
            ev(
                "assistant.message.start",
                1,
                json!({"messageId": "u3", "role": "user", "text": "again", "startedAt": 5_000}),
            ),
            ev(
                "assistant.message.start",
                2,
                json!({"messageId": "a3", "role": "assistant", "parentId": "u3", "startedAt": 5_100}),
            ),
            ev(
                "assistant.message.end",
                3,
                json!({"messageId": "a3", "text": "partial", "error": {"code": "ASSISTANT_ERROR", "message": "Rate limit exceeded"}}),
            ),
            ev(
                "session.lifecycle",
                4,
                json!({"state": "retry", "attempt": 1, "next": 9000, "message": "Rate limit exceeded"}),
            ),
        ],
    );
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let r = rows(&timeline);
    let reply = r
        .iter()
        .find_map(|row| match &row.kind {
            RowKind::Assistant(a) if a.message_id == "a3" => Some(a),
            _ => None,
        })
        .expect("reply");
    assert!(reply.working, "a retry keeps the reply working");
    assert_eq!(
        reply.error.as_ref().map(|e| e.text.as_str()),
        Some("Retrying after an error:\n`Rate limit exceeded`")
    );
    assert!(reply.footer.is_none());
}

#[test]
fn a_notice_during_a_turn_renders_inside_it_and_an_idle_notice_trails() {
    let mut s = settled_session();
    apply(
        &mut s,
        &[
            ev("session.lifecycle", 1, json!({"state": "busy"})),
            ev(
                "assistant.message.start",
                2,
                json!({"messageId": "u3", "role": "user", "text": "go", "startedAt": 5_000}),
            ),
            ev(
                "extension.notify",
                3,
                json!({"id": "n1", "message": "Check passed", "level": "info", "createdAt": 5_050}),
            ),
            ev(
                "assistant.message.start",
                4,
                json!({"messageId": "a3", "role": "assistant", "parentId": "u3", "startedAt": 5_100}),
            ),
        ],
    );
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let r = rows(&timeline);
    let notice = r
        .iter()
        .find(|row| matches!(row.kind, RowKind::Notice(_)))
        .expect("turn notice");
    assert_eq!(notice.turn_id.as_deref(), Some("u3"));

    apply(
        &mut s,
        &[
            ev(
                "assistant.message.end",
                5,
                json!({"messageId": "a3", "text": "done"}),
            ),
            ev("session.lifecycle", 6, json!({"state": "idle"})),
            ev(
                "extension.notify",
                7,
                json!({"id": "n2", "message": "Backup started", "level": "info", "createdAt": 90_000}),
            ),
        ],
    );
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let r = rows(&timeline);
    let last = r.last().unwrap();
    assert!(
        matches!(&last.kind, RowKind::Ungrouped(Ungrouped::Notice(n)) if n.text == "Backup started")
    );
    assert_eq!(last.turn_id, None);
}

#[test]
fn recorded_shell_commands_render_as_shell_rows() {
    let s = store_with(&detail(
        json!([
            user_msg("u1", "hi", 1_000.0),
            assistant_msg("a1", "u1", "hello", 2_000.0, json!([]), json!({})),
            extension_msg(
                "x1",
                "pichamber.bash",
                3_000.0,
                json!({"details": {"command": "false", "output": "", "exitCode": 1, "excludeFromContext": true}})
            ),
        ]),
        json!({}),
    ));
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let r = rows(&timeline);
    let bash = r
        .iter()
        .find_map(|row| match &row.kind {
            RowKind::Ungrouped(Ungrouped::Bash(b)) => Some(b),
            _ => None,
        })
        .expect("shell row");
    assert_eq!(bash.command, "false");
    assert_eq!(bash.status, Some(BashStatus::ExitCode(1)));
    assert_eq!(bash.status.as_ref().unwrap().text(), "Exit code 1");
    assert_eq!(bash.marks(), ["· Not sent to the model"]);
    assert_eq!(r.last().unwrap().key, "msg:x1");
}

#[test]
fn long_histories_fold_older_turns_behind_a_gate() {
    let mut messages = Vec::new();
    for i in 0..5 {
        let at = f64::from(i) * 1_000.0 + 1_000.0;
        messages.push(user_msg(&format!("u{i}"), "q", at));
        messages.push(assistant_msg(
            &format!("a{i}"),
            &format!("u{i}"),
            "a",
            at + 500.0,
            json!([]),
            json!({}),
        ));
    }
    let s = store_with(&detail(json!(messages), json!({})));
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let mut view = ViewStates::default();
    view.observe(&timeline);
    let r = timeline.rows(&view);
    match &r[0].kind {
        RowKind::HistoryGate { turn_ids } => assert_eq!(turn_ids, &["u0", "u1"]),
        other => panic!("{other:?}"),
    }
    view.revealed_older_turns = 2;
    assert!(!matches!(
        timeline.rows(&view)[0].kind,
        RowKind::HistoryGate { .. }
    ));
}

#[test]
fn show_all_agent_responses_also_puts_progress_text_in_the_body_muted() {
    let s = store_with(&detail(
        json!([
            user_msg("u1", "do it", 1_000.0),
            assistant_msg(
                "a1",
                "u1",
                "",
                2_000.0,
                json!([
                    text_part("p1", 0, "First I will look."),
                    tool_part("t1", 1, "read", "completed", json!({"path": "/work/a.ts"})),
                ]),
                json!({})
            ),
            assistant_msg(
                "a2",
                "u1",
                "",
                3_000.0,
                json!([text_part("p2", 0, "Done.")]),
                json!({})
            ),
        ]),
        json!({}),
    ));
    let body_kinds = |responses| {
        let options = ProjectOptions {
            agent_responses: responses,
            ..Default::default()
        };
        rows(&project(t(&s), &options, None, None))
            .into_iter()
            .filter_map(|row| match row.kind {
                RowKind::Assistant(a) => Some((
                    a.message_id,
                    a.parts.into_iter().map(|p| p.kind).collect::<Vec<_>>(),
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        body_kinds(AgentResponses::Final),
        [("a2".to_owned(), vec![BodyKind::Text { muted: false }])]
    );
    assert_eq!(
        body_kinds(AgentResponses::All),
        [
            ("a1".to_owned(), vec![BodyKind::Text { muted: true }]),
            ("a2".to_owned(), vec![BodyKind::Text { muted: false }]),
        ]
    );
}

#[test]
fn a_steer_settles_the_previous_turn_as_steered() {
    let mut s = store_with(&detail(
        json!([
            user_msg("u1", "first", 1_000.0),
            assistant_msg(
                "a1",
                "u1",
                "working",
                2_000.0,
                json!([]),
                json!({"streaming": true})
            ),
        ]),
        json!({"isStreaming": true, "lifecycle": "busy"}),
    ));
    apply(
        &mut s,
        &[ev(
            "assistant.message.start",
            1,
            json!({"messageId": "u2", "role": "user", "text": "steer", "startedAt": 4_000}),
        )],
    );
    let timeline = project(t(&s), &ProjectOptions::default(), None, None);
    let r = rows(&timeline);
    let statuses: Vec<&HeaderStatus> = r
        .iter()
        .filter_map(|row| match &row.kind {
            RowKind::Header { status, .. } => Some(status),
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses[0].label(false).as_deref(),
        Some("Worked for 3.0s · Steered")
    );
    assert!(timeline.turns()[1].is_steering());
}

/// `turnProjectionCache.test.ts`: the show-all toggle changes the key; here
/// it drops every cached turn.
#[test]
fn changing_the_show_all_option_rehydrates_every_turn() {
    let s = settled_session();
    let mut cache = TimelineCache::new();
    let final_only = ProjectOptions::default();
    cache.update(t(&s), &final_only, Dirty::All);
    cache.update(t(&s), &final_only, Dirty::Session);
    assert_eq!(cache.last_hydrated, 0, "unchanged input reuses every turn");
    let all = ProjectOptions {
        agent_responses: AgentResponses::All,
        ..Default::default()
    };
    cache.update(t(&s), &all, Dirty::Session);
    assert_eq!(cache.last_hydrated, 2);
}
