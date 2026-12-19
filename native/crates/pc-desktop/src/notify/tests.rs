use super::*;
use pc_protocol::model::PendingInputSummary;

fn on() -> NotifySettings {
    NotifySettings {
        native_notifications_enabled: true,
        ..NotifySettings::default()
    }
}

fn win(current: Option<&str>, visible: bool, focused: bool) -> WindowContext {
    WindowContext {
        current_session_id: current.map(str::to_owned),
        visible,
        focused,
    }
}

fn away() -> WindowContext {
    win(None, false, false)
}

fn settled(id: &str, seq: u64, error: bool) -> TurnSettled {
    TurnSettled {
        session_id: id.into(),
        directory: Some("/repo".into()),
        title: Some("Fix notifications".into()),
        sequence: seq,
        error,
    }
}

fn opened(id: &str, since: f64, kind: PendingInputKind) -> InputOpened {
    InputOpened {
        session_id: id.into(),
        directory: Some("/repo".into()),
        label: "Fix notifications".into(),
        since,
        kind,
    }
}

// ---- ported from notification-store.test.ts --------------------------------

#[test]
fn records_one_unseen_complete_per_session_until_it_is_viewed() {
    let mut n = Notifier::new();
    let w = win(Some("other"), true, true);
    let s = NotifySettings::default();
    n.turn_settled(&settled("s1", 1, false), &w, &s, 0.0);
    n.turn_settled(&settled("s1", 2, false), &w, &s, 1.0);
    assert_eq!(n.session_unseen_count("s1"), 1);
    assert_eq!(n.project_unseen_count("/repo"), 1);

    n.mark_session_viewed("s1");
    assert_eq!(n.session_unseen_count("s1"), 0);
    assert_eq!(n.project_unseen_count("/repo"), 0);
    n.turn_settled(&settled("s1", 3, false), &w, &s, 2.0);
    assert_eq!(n.session_unseen_count("s1"), 1);
}

#[test]
fn records_terminal_errors_as_error_attention() {
    let mut n = Notifier::new();
    n.turn_settled(
        &settled("s1", 1, true),
        &win(None, true, true),
        &NotifySettings::default(),
        0.0,
    );
    assert_eq!(n.session_unseen_count("s1"), 1);
    assert!(n.session_has_error("s1"));
    assert!(n.project_has_error("/repo"));
    n.mark_project_viewed("/repo");
    assert!(!n.session_has_error("s1"));
}

#[test]
fn the_selected_session_is_never_recorded_unseen() {
    let mut n = Notifier::new();
    n.turn_settled(
        &settled("s1", 1, false),
        &win(Some("s1"), true, true),
        &NotifySettings::default(),
        0.0,
    );
    assert_eq!(n.session_unseen_count("s1"), 0);
}

#[test]
fn dispatches_enabled_completion_and_error_notifications_with_event_stable_tags() {
    let mut n = Notifier::new();
    let w = away();
    let c = n
        .turn_settled(&settled("s1", 8, false), &w, &on(), 0.0)
        .unwrap();
    assert_eq!(c.title, "Work completed");
    assert_eq!(c.body, "Fix notifications");
    assert_eq!(c.tag, "pichamber:completion:s1:8");
    assert_eq!(c.kind, NotificationKind::Completion);
    assert_eq!(c.session_id, "s1");
    let e = n
        .turn_settled(&settled("s1", 9, true), &w, &on(), 1.0)
        .unwrap();
    assert_eq!(e.title, "Work failed");
    assert_eq!(e.tag, "pichamber:error:s1:9");
    assert_eq!(e.kind, NotificationKind::Error);
}

#[test]
fn completion_and_error_respect_every_gate() {
    let w = away();
    let mut n = Notifier::new();
    assert!(
        n.turn_settled(&settled("a", 1, false), &w, &NotifySettings::default(), 0.0)
            .is_none()
    );

    let no_completion = NotifySettings {
        notify_on_completion: false,
        ..on()
    };
    assert!(
        n.turn_settled(&settled("b", 1, false), &w, &no_completion, 0.0)
            .is_none()
    );
    assert!(
        n.turn_settled(&settled("b", 2, true), &w, &no_completion, 0.0)
            .is_some()
    );

    let no_error = NotifySettings {
        notify_on_error: false,
        ..on()
    };
    assert!(
        n.turn_settled(&settled("c", 1, true), &w, &no_error, 0.0)
            .is_none()
    );
    assert!(
        n.turn_settled(&settled("c", 2, false), &w, &no_error, 0.0)
            .is_some()
    );
}

#[test]
fn blank_titles_fall_back_to_the_review_body() {
    let mut n = Notifier::new();
    let mut s = settled("s1", 1, false);
    s.title = Some("   ".into());
    assert_eq!(
        n.turn_settled(&s, &away(), &on(), 0.0).unwrap().body,
        DEFAULT_SESSION_BODY
    );
    s.title = None;
    s.sequence = 2;
    assert_eq!(
        n.turn_settled(&s, &away(), &on(), 0.0).unwrap().body,
        DEFAULT_SESSION_BODY
    );
}

#[test]
fn dispatches_input_needed_notifications_with_fixed_titles_and_since_scoped_tags() {
    let mut n = Notifier::new();
    let out = n.input_opened(
        &opened("s1", 111.0, PendingInputKind::Input),
        &away(),
        &on(),
        1000.0,
        None,
    );
    assert_eq!(out.notifications.len(), 1);
    let note = &out.notifications[0];
    assert_eq!(note.title, "Input needed");
    assert_eq!(note.body, "Fix notifications");
    assert_eq!(note.tag, "pichamber:input:s1:111");
    assert_eq!(note.kind, NotificationKind::Input);
    assert_eq!(out.toasts[0].title, "Input needed");

    let out = n.input_opened(
        &opened("s1", 222.0, PendingInputKind::Approval),
        &away(),
        &on(),
        1000.0,
        None,
    );
    assert_eq!(out.notifications[0].title, "Approval needed");
    assert_eq!(out.notifications[0].tag, "pichamber:input:s1:222");
}

#[test]
fn input_needed_tag_builder() {
    assert_eq!(
        input_notification_tag("s1", 111.0),
        "pichamber:input:s1:111"
    );
    assert_eq!(
        input_notification_tag("s1", 1_700_000_000_123.0),
        "pichamber:input:s1:1700000000123"
    );
}

#[test]
fn input_needed_dispatch_respects_gates_and_falls_back_without_a_title() {
    let w = away();
    let mut n = Notifier::new();
    let off = NotifySettings::default();
    let out = n.input_opened(
        &opened("s1", 1.0, PendingInputKind::Input),
        &w,
        &off,
        1000.0,
        None,
    );
    assert!(out.notifications.is_empty());
    assert_eq!(
        out.toasts.len(),
        1,
        "the toast does not depend on native notifications"
    );

    let muted = NotifySettings {
        notify_on_input_needed: false,
        ..on()
    };
    let out = n.input_opened(
        &opened("s2", 1.0, PendingInputKind::Input),
        &w,
        &muted,
        1000.0,
        None,
    );
    assert!(out.notifications.is_empty());

    let mut blank = opened("s3", 1.0, PendingInputKind::Input);
    blank.label = "  ".into();
    let out = n.input_opened(&blank, &w, &on(), 1000.0, None);
    assert_eq!(out.notifications[0].body, DEFAULT_INPUT_BODY);
}

// ---- require-hidden and dedupe (Electron main) -----------------------------

#[test]
fn hidden_only_mode_stays_quiet_while_a_window_is_focused() {
    let mut n = Notifier::new();
    let focused = win(Some("other"), true, true);
    assert!(
        n.turn_settled(&settled("s1", 1, false), &focused, &on(), 0.0)
            .is_none()
    );
    // The unseen record is still kept: only the OS notification is suppressed.
    assert_eq!(n.session_unseen_count("s1"), 1);
}

#[test]
fn always_mode_notifies_even_while_focused_on_that_session() {
    let mut n = Notifier::new();
    let always = NotifySettings {
        notification_mode: NotificationMode::Always,
        ..on()
    };
    let w = win(Some("s1"), true, true);
    assert!(
        n.turn_settled(&settled("s1", 1, false), &w, &always, 0.0)
            .is_some()
    );
}

#[test]
fn same_tag_is_dropped_inside_five_seconds_only() {
    let mut n = Notifier::new();
    let w = away();
    assert!(
        n.turn_settled(&settled("s1", 1, false), &w, &on(), 1000.0)
            .is_some()
    );
    assert!(
        n.turn_settled(&settled("s1", 1, false), &w, &on(), 5999.0)
            .is_none()
    );
    assert!(
        n.turn_settled(&settled("s1", 1, false), &w, &on(), 6000.0)
            .is_some()
    );
    // A different sequence is a different tag.
    assert!(
        n.turn_settled(&settled("s1", 2, false), &w, &on(), 6001.0)
            .is_some()
    );
}

#[test]
fn suppressed_notifications_do_not_claim_the_tag() {
    let mut n = Notifier::new();
    assert!(
        n.turn_settled(&settled("s1", 1, false), &win(None, true, true), &on(), 0.0)
            .is_none()
    );
    assert!(
        n.turn_settled(&settled("s1", 1, false), &away(), &on(), 100.0)
            .is_some()
    );
}

// ---- decideInputAlert (inputAlertDecision.test.ts) --------------------------

fn ctx(
    is_current: bool,
    visible: bool,
    focused: bool,
    mode: NotificationMode,
    age_ms: f64,
) -> InputAlertContext {
    InputAlertContext {
        is_current,
        visible,
        focused,
        mode,
        age_ms,
    }
}

#[test]
fn decide_stays_quiet_when_current_visible_and_focused() {
    assert_eq!(
        decide_input_alert(&ctx(true, true, true, NotificationMode::HiddenOnly, 1000.0)),
        InputAlertDecision::None
    );
    assert_eq!(
        decide_input_alert(&ctx(true, true, true, NotificationMode::Always, 1000.0)),
        InputAlertDecision::None
    );
}

#[test]
fn decide_toasts_for_a_background_session_while_focused() {
    assert_eq!(
        decide_input_alert(&ctx(
            false,
            true,
            true,
            NotificationMode::HiddenOnly,
            1000.0
        )),
        InputAlertDecision::Toast
    );
}

#[test]
fn decide_notifies_when_hidden_or_unfocused() {
    for (current, visible, focused) in [
        (false, false, false),
        (true, true, false),
        (true, false, false),
    ] {
        assert_eq!(
            decide_input_alert(&ctx(
                current,
                visible,
                focused,
                NotificationMode::HiddenOnly,
                1000.0
            )),
            InputAlertDecision::ToastAndNotify
        );
    }
}

#[test]
fn decide_notifies_in_always_mode_for_a_background_session() {
    assert_eq!(
        decide_input_alert(&ctx(false, true, true, NotificationMode::Always, 1000.0)),
        InputAlertDecision::ToastAndNotify
    );
}

#[test]
fn decide_ignores_replay_bursts_older_than_ten_minutes() {
    assert_eq!(PENDING_INPUT_MAX_ALERT_AGE_MS, 600_000.0);
    assert_eq!(
        decide_input_alert(&ctx(
            false,
            false,
            false,
            NotificationMode::HiddenOnly,
            PENDING_INPUT_MAX_ALERT_AGE_MS + 1.0
        )),
        InputAlertDecision::None
    );
    assert_eq!(
        decide_input_alert(&ctx(
            false,
            false,
            false,
            NotificationMode::HiddenOnly,
            PENDING_INPUT_MAX_ALERT_AGE_MS
        )),
        InputAlertDecision::ToastAndNotify
    );
}

#[test]
fn decide_rejects_non_finite_ages() {
    for age in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            decide_input_alert(&ctx(false, false, false, NotificationMode::HiddenOnly, age)),
            InputAlertDecision::None
        );
    }
}

#[test]
fn decide_treats_slightly_negative_ages_as_fresh() {
    assert_eq!(
        decide_input_alert(&ctx(
            false,
            false,
            false,
            NotificationMode::HiddenOnly,
            -1.0
        )),
        InputAlertDecision::ToastAndNotify
    );
    assert_eq!(
        decide_input_alert(&ctx(
            false,
            true,
            true,
            NotificationMode::HiddenOnly,
            -5000.0
        )),
        InputAlertDecision::Toast
    );
}

#[test]
fn server_clock_sample_corrects_skew() {
    // Client clock 1h ahead of the server: the raw age would be an hour.
    let now = 10_000_000.0;
    let server_now = now - 3_600_000.0;
    let since = server_now - 1000.0;
    let mut n = Notifier::new();
    let out = n.input_opened(
        &opened("s1", since, PendingInputKind::Input),
        &away(),
        &on(),
        now,
        Some(server_now),
    );
    assert_eq!(out.toasts.len(), 1);
    let mut n = Notifier::new();
    let out = n.input_opened(
        &opened("s1", since, PendingInputKind::Input),
        &away(),
        &on(),
        now,
        None,
    );
    assert!(out.is_empty(), "without a sample the raw age is stale");
    assert_eq!(to_client_timestamp(f64::NAN, None, 0.0), None);
}

// ---- alert lifecycle ---------------------------------------------------------

#[test]
fn toast_only_alert_is_dismissed_without_a_close_tag() {
    let mut n = Notifier::new();
    let w = win(Some("other"), true, true);
    let out = n.input_opened(
        &opened("s1", 1000.0, PendingInputKind::Input),
        &w,
        &on(),
        2000.0,
        None,
    );
    assert_eq!(out.toasts.len(), 1);
    assert!(out.notifications.is_empty());
    assert_eq!(
        n.input_cleared("s1"),
        Some(Dismissal {
            session_id: "s1".into(),
            close_tag: None,
            dismiss_toast: true
        })
    );
    assert_eq!(n.input_cleared("s1"), None);
}

#[test]
fn notifying_alert_remembers_its_tag_for_closing() {
    let mut n = Notifier::new();
    n.input_opened(
        &opened("s1", 1000.0, PendingInputKind::Input),
        &away(),
        &on(),
        2000.0,
        None,
    );
    let d = n.session_opened("s1").unwrap();
    assert_eq!(d.close_tag.as_deref(), Some("pichamber:input:s1:1000"));
    assert!(d.dismiss_toast);
}

#[test]
fn quiet_decisions_raise_nothing() {
    let mut n = Notifier::new();
    let w = win(Some("s1"), true, true);
    let out = n.input_opened(
        &opened("s1", 1000.0, PendingInputKind::Input),
        &w,
        &on(),
        2000.0,
        None,
    );
    assert!(out.is_empty());
    assert_eq!(n.dismiss_session("s1"), None);
}

#[test]
fn opening_a_session_marks_it_viewed_and_deleting_forgets_it() {
    let mut n = Notifier::new();
    n.turn_settled(
        &settled("s1", 1, false),
        &win(None, true, true),
        &NotifySettings::default(),
        0.0,
    );
    assert_eq!(n.session_unseen_count("s1"), 1);
    n.session_opened("s1");
    assert_eq!(n.session_unseen_count("s1"), 0);
    n.turn_settled(
        &settled("s1", 2, false),
        &win(None, true, true),
        &NotifySettings::default(),
        1.0,
    );
    n.session_deleted("s1");
    assert_eq!(n.session_unseen_count("s1"), 0);
}

#[test]
fn runtime_reset_dismisses_everything_and_resets_the_baseline() {
    let mut n = Notifier::new();
    n.input_opened(
        &opened("a", 1000.0, PendingInputKind::Input),
        &away(),
        &on(),
        2000.0,
        None,
    );
    n.input_opened(
        &opened("b", 1000.0, PendingInputKind::Input),
        &win(Some("x"), true, true),
        &on(),
        2000.0,
        None,
    );
    let mut dismissed = n.runtime_reset();
    dismissed.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    assert_eq!(dismissed.len(), 2);
    assert!(dismissed[0].close_tag.is_some());
    assert!(dismissed[1].close_tag.is_none());
    assert!(n.runtime_reset().is_empty());
}

#[test]
fn unseen_records_are_capped_and_expire() {
    let mut n = Notifier::new();
    let w = win(None, true, true);
    let s = NotifySettings::default();
    for i in 0..(MAX_UNSEEN_RECORDS + 20) {
        n.turn_settled(&settled(&format!("s{i}"), 1, false), &w, &s, i as f64);
    }
    assert_eq!(n.unseen.len(), MAX_UNSEEN_RECORDS);
    assert_eq!(n.session_unseen_count("s0"), 0, "oldest dropped");
    assert_eq!(
        n.session_unseen_count(&format!("s{}", MAX_UNSEEN_RECORDS + 19)),
        1
    );

    let mut n = Notifier::new();
    n.turn_settled(&settled("old", 1, false), &w, &s, 0.0);
    n.turn_settled(&settled("new", 1, false), &w, &s, UNSEEN_TTL_MS + 1.0);
    assert_eq!(n.session_unseen_count("old"), 0);
    assert_eq!(n.session_unseen_count("new"), 1);
}

// ---- stale reconciliation (NeedsInputAlerts.test.ts) -------------------------

fn waiting() -> PendingInput {
    PendingInput::Waiting(PendingInputSummary {
        count: 1,
        kind: PendingInputKind::Input,
        since: 1000.0,
    })
}

#[test]
fn stale_keeps_sessions_the_catalog_still_reports_as_needing_input() {
    let needing: HashSet<&str> = ["s1"].into();
    let stale = stale_needing_alert_sessions(&["s1".into()], &needing, |_| Some(waiting()));
    assert!(stale.is_empty());
}

#[test]
fn stale_dismisses_known_clear_even_when_the_needing_set_lags() {
    let stale = stale_needing_alert_sessions(&["s1".into()], &HashSet::new(), |_| {
        Some(PendingInput::Nothing)
    });
    assert_eq!(stale, ["s1"]);
}

#[test]
fn stale_keeps_missing_rows_and_unknown_state() {
    assert!(stale_needing_alert_sessions(&["gone".into()], &HashSet::new(), |_| None).is_empty());
    assert!(
        stale_needing_alert_sessions(&["s1".into()], &HashSet::new(), |_| Some(
            PendingInput::Unknown
        ))
        .is_empty()
    );
}

#[test]
fn stale_reconciles_a_mix_independently_and_never_looks_up_nothing() {
    let needing: HashSet<&str> = ["needing"].into();
    let stale = stale_needing_alert_sessions(
        &[
            "needing".into(),
            "cleared".into(),
            "unknown".into(),
            "deleted".into(),
        ],
        &needing,
        |id| match id {
            "needing" => Some(waiting()),
            "cleared" => Some(PendingInput::Nothing),
            "unknown" => Some(PendingInput::Unknown),
            _ => None,
        },
    );
    assert_eq!(stale, ["cleared"]);
    let none =
        stale_needing_alert_sessions(&[], &HashSet::new(), |_| panic!("lookup must not run"));
    assert!(none.is_empty());
}

#[test]
fn relabels_toasts_whose_label_resolved_later() {
    let raised = [("s1", "Untitled session")];
    assert_eq!(
        relabeled_alert_toasts(raised, |_| "Awaiting first prompt".into()),
        [("s1".to_owned(), "Awaiting first prompt".to_owned())]
    );
    let raised = [("s1", "Deploy pipeline"), ("s2", "Awaiting first prompt")];
    let out = relabeled_alert_toasts(raised, |id| {
        if id == "s1" {
            "Deploy pipeline"
        } else {
            "Fix login"
        }
        .into()
    });
    assert_eq!(out, [("s2".to_owned(), "Fix login".to_owned())]);
}

// ---- observe() over snapshots -------------------------------------------------

fn view(phase: Phase, pending: PendingInput) -> SessionView {
    SessionView {
        directory: "/repo".into(),
        title: Some("Fix notifications".into()),
        phase,
        pending_input: pending,
    }
}

fn snap(rows: &[(&str, SessionView)]) -> CatalogSnapshot {
    CatalogSnapshot(
        rows.iter()
            .map(|(id, v)| ((*id).to_owned(), v.clone()))
            .collect(),
    )
}

fn env<'a>(
    w: &'a WindowContext,
    s: &'a NotifySettings,
    seq: &'a HashMap<String, u64>,
    now: f64,
) -> Observe<'a> {
    Observe {
        window: w,
        settings: s,
        now_ms: now,
        server_now: None,
        sequences: seq,
    }
}

#[test]
fn first_snapshot_only_establishes_the_baseline() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, waiting()))]),
        &env(&w, &s, &seq, 2000.0),
    );
    assert!(out.is_empty());
    assert_eq!(n.session_unseen_count("s1"), 0);
}

#[test]
fn active_to_idle_notifies_once_and_records_unseen() {
    let mut n = Notifier::new();
    let (w, s) = (win(Some("other"), false, false), on());
    let seq: HashMap<String, u64> = [("s1".to_owned(), 42)].into();
    n.observe(
        snap(&[("s1", view(Phase::Active, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 1.0),
    );
    assert_eq!(out.notifications.len(), 1);
    assert_eq!(out.notifications[0].tag, "pichamber:completion:s1:42");
    assert_eq!(n.session_unseen_count("s1"), 1);
    // Idle to idle is not a transition.
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 2.0),
    );
    assert!(out.is_empty());
}

#[test]
fn active_to_error_notifies_as_error() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    n.observe(
        snap(&[("s1", view(Phase::Active, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    let out = n.observe(
        snap(&[("s1", view(Phase::Error, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 1.0),
    );
    assert_eq!(out.notifications[0].kind, NotificationKind::Error);
    assert!(n.session_has_error("s1"));
}

#[test]
fn interruption_and_unknown_origins_do_not_notify() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    n.observe(
        snap(&[("s1", view(Phase::Active, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    // Interrupted settles silently; a brand-new idle row is not a settle.
    let out = n.observe(
        snap(&[
            ("s1", view(Phase::Interrupted, PendingInput::Nothing)),
            ("s2", view(Phase::Idle, PendingInput::Nothing)),
        ]),
        &env(&w, &s, &seq, 1.0),
    );
    assert!(out.is_empty());
    assert_eq!(n.session_unseen_count("s1"), 0);
}

#[test]
fn a_row_disappearing_never_notifies_or_dismisses() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    n.observe(
        snap(&[("s1", view(Phase::Active, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    let out = n.observe(snap(&[]), &env(&w, &s, &seq, 1.0));
    assert!(out.is_empty());

    // A raised alert survives its row vanishing from a listing.
    let mut n = Notifier::new();
    n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    n.observe(
        snap(&[("s1", view(Phase::Idle, waiting()))]),
        &env(&w, &s, &seq, 2000.0),
    );
    let out = n.observe(snap(&[]), &env(&w, &s, &seq, 2001.0));
    assert!(out.dismissals.is_empty());
    assert!(n.dismiss_session("s1").is_some());
}

#[test]
fn pending_input_opening_alerts_and_clearing_dismisses() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 0.0),
    );
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, waiting()))]),
        &env(&w, &s, &seq, 2000.0),
    );
    assert_eq!(out.toasts.len(), 1);
    assert_eq!(out.notifications[0].tag, "pichamber:input:s1:1000");
    assert_eq!(out.notifications[0].body, "Fix notifications");

    // The same waiting summary again changes nothing.
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, waiting()))]),
        &env(&w, &s, &seq, 2001.0),
    );
    assert!(out.is_empty());

    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Nothing))]),
        &env(&w, &s, &seq, 2002.0),
    );
    assert_eq!(out.dismissals.len(), 1);
    assert_eq!(
        out.dismissals[0].close_tag.as_deref(),
        Some("pichamber:input:s1:1000")
    );
}

#[test]
fn unknown_pending_input_is_not_a_baseline() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    n.observe(
        snap(&[("s1", view(Phase::Idle, PendingInput::Unknown))]),
        &env(&w, &s, &seq, 0.0),
    );
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, waiting()))]),
        &env(&w, &s, &seq, 2000.0),
    );
    assert!(
        out.is_empty(),
        "an Unknown to Waiting change may be a refetch, not a live event"
    );
}

#[test]
fn a_new_request_cycle_gets_a_new_tag() {
    let mut n = Notifier::new();
    let (w, s, seq) = (away(), on(), HashMap::new());
    let at = |since: f64| {
        PendingInput::Waiting(PendingInputSummary {
            count: 1,
            kind: PendingInputKind::Input,
            since,
        })
    };
    n.observe(
        snap(&[("s1", view(Phase::Idle, at(1000.0)))]),
        &env(&w, &s, &seq, 2000.0),
    );
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, at(1500.0)))]),
        &env(&w, &s, &seq, 2100.0),
    );
    assert_eq!(out.notifications[0].tag, "pichamber:input:s1:1500");
    // A count-only change is not a new cycle.
    let more = PendingInput::Waiting(PendingInputSummary {
        count: 2,
        kind: PendingInputKind::Input,
        since: 1500.0,
    });
    let out = n.observe(
        snap(&[("s1", view(Phase::Idle, more))]),
        &env(&w, &s, &seq, 2200.0),
    );
    assert!(out.is_empty());
}

#[test]
fn from_catalog_of_an_empty_store_is_empty() {
    let store = pc_sync::Store::new();
    assert!(CatalogSnapshot::from_catalog(store.catalog()).0.is_empty());
}

#[test]
fn settings_round_trip_with_app_defaults() {
    let d: NotifySettings = serde_json::from_str("{}").unwrap();
    assert_eq!(d, NotifySettings::default());
    assert!(!d.native_notifications_enabled);
    assert!(d.notify_on_input_needed);
    let s: NotifySettings = serde_json::from_str(
        r#"{"nativeNotificationsEnabled":true,"notificationMode":"always","notifyOnError":false}"#,
    )
    .unwrap();
    assert_eq!(s.notification_mode, NotificationMode::Always);
    assert!(!s.notify_on_error);
    assert!(s.notify_on_completion);
}
