use pc_sync::Store;

use super::*;

fn session(id: &str) -> TraySession {
    TraySession {
        id: id.into(),
        title: format!("title {id}"),
        ..TraySession::default()
    }
}

fn approval(kind: ApprovalKind, title: &str, label: &str) -> TrayApproval {
    TrayApproval {
        id: "a1".into(),
        kind,
        session_id: "s1".into(),
        session_title: title.into(),
        label: label.into(),
        directory: "/r".into(),
    }
}

#[test]
fn empty_catalog_has_no_attention() {
    let store = Store::new();
    assert_eq!(attention_count(store.catalog()), 0);
    assert!(sessions_needing_input(store.catalog()).is_empty());
}

#[test]
fn dock_badge_setting_gates_only_the_desktop_surface() {
    assert_eq!(effective_badge_count(3, false, true), 0);
    assert_eq!(effective_badge_count(3, true, true), 3);
    assert_eq!(effective_badge_count(3, false, false), 3);
}

#[test]
fn needs_input_labels() {
    assert_eq!(
        format_needs_input_label(&PendingInputKind::Approval, 1),
        "Needs approval"
    );
    assert_eq!(
        format_needs_input_label(&PendingInputKind::Input, 1),
        "Needs input"
    );
    assert_eq!(
        format_needs_input_label(&PendingInputKind::Input, 3),
        "Needs input (3 requests)"
    );
    assert_eq!(
        format_sessions_needing_input_label(1),
        "A session needs input"
    );
    assert_eq!(
        format_sessions_needing_input_label(4),
        "4 sessions need input"
    );
}

#[test]
fn attention_rank_matches_the_sidebar() {
    let waiting = PendingInput::Waiting(PendingInputSummary {
        count: 1,
        kind: PendingInputKind::Input,
        since: 1.0,
    });
    // Needs input wins even while streaming or active.
    assert_eq!(
        resolve_session_attention(&waiting, true, 5, true),
        Some(SessionAttention::NeedsInput)
    );
    assert_eq!(
        resolve_session_attention(&PendingInput::Nothing, true, 0, false),
        Some(SessionAttention::Working)
    );
    assert_eq!(
        resolve_session_attention(&PendingInput::Unknown, false, 1, false),
        Some(SessionAttention::Unread)
    );
    // The visible session is never "unread"; zero counts are nothing.
    assert_eq!(
        resolve_session_attention(&PendingInput::Nothing, false, 1, true),
        None
    );
    assert_eq!(
        resolve_session_attention(&PendingInput::Nothing, false, 0, false),
        None
    );
    // A zero-count summary is not pending.
    let zero = PendingInput::Waiting(PendingInputSummary {
        count: 0,
        kind: PendingInputKind::Input,
        since: 1.0,
    });
    assert_eq!(resolve_session_attention(&zero, false, 0, false), None);
}

#[test]
fn aggregator_takes_max_per_origin_and_sums_origins() {
    let mut a = BadgeAggregator::new();
    assert_eq!(a.set("1", "http://a", 2.0), 2);
    // Same origin: the larger count wins, not the sum.
    assert_eq!(a.set("2", "http://a", 3.0), 3);
    // An idle window cannot hide another's count.
    assert_eq!(a.set("3", "http://a", 0.0), 3);
    // Distinct origin adds.
    assert_eq!(a.set("4", "http://b", 4.0), 7);
    assert_eq!(a.remove("2"), 6);
    assert_eq!(a.len(), 3);
    a.clear();
    assert_eq!(a.total(), 0);
    assert!(a.is_empty());
}

#[test]
fn aggregator_normalises_input() {
    let mut a = BadgeAggregator::new();
    assert_eq!(a.set("", "o", 5.0), 0);
    assert_eq!(a.set("1", "", 2.9), 2);
    assert_eq!(a.set("2", "  ", 3.0), 3, "blank origins share one bucket");
    assert_eq!(a.set("3", "o", f64::NAN), 3);
    assert_eq!(a.set("3", "o", -4.0), 3);
    assert_eq!(a.set("3", "o", f64::INFINITY), 3);
    assert_eq!(normalize_count(1e30), u32::MAX);
}

#[test]
fn origin_of_url_cases() {
    assert_eq!(
        origin_of_url("HTTP://Host:8080/a/b?q#f"),
        "http://host:8080"
    );
    assert_eq!(origin_of_url("  "), "__unknown__");
    assert_eq!(origin_of_url("not a url"), "not a url");
    assert_eq!(origin_of_url("http://u:p@host/x"), "http://host");
}

#[test]
fn tray_title_prefers_approvals_then_errors() {
    let mut snap = TraySnapshot::default();
    assert_eq!(tray_view(&snap).title, "");
    snap.sessions.push(TraySession {
        has_error: true,
        ..session("s1")
    });
    assert_eq!(tray_view(&snap).title, "▲ 1");
    snap.approvals
        .push(approval(ApprovalKind::Permission, "t", "l"));
    assert_eq!(tray_view(&snap).title, "◆ 1");
}

#[test]
fn tray_icon_state_priority() {
    let mut snap = TraySnapshot::default();
    assert_eq!(tray_view(&snap).icon, TrayIconState::Idle);
    snap.sessions.push(TraySession {
        unseen: 2,
        ..session("s1")
    });
    assert_eq!(tray_view(&snap).icon, TrayIconState::Unseen);
    snap.sessions.push(TraySession {
        status: TrayStatus::Retry,
        ..session("s2")
    });
    assert_eq!(tray_view(&snap).icon, TrayIconState::Busy);
}

#[test]
fn tray_tooltip_text() {
    let none = TrayCounts::default();
    assert_eq!(tray_tooltip(&none, 0), "PiChamber — no active sessions");
    assert_eq!(tray_tooltip(&none, 1), "PiChamber — 1 session · idle");
    assert_eq!(tray_tooltip(&none, 2), "PiChamber — 2 sessions · idle");
    let all = TrayCounts {
        busy: 1,
        error: 2,
        approvals: 3,
        unseen: 4,
    };
    assert_eq!(
        tray_tooltip(&all, 5),
        "PiChamber — 5 sessions · 3 awaiting approval, 2 with errors, 1 working, 4 unread"
    );
}

#[test]
fn unread_counts_sum_across_sessions() {
    let snap = TraySnapshot {
        sessions: vec![
            TraySession {
                unseen: 2,
                ..session("a")
            },
            TraySession {
                unseen: 3,
                ..session("b")
            },
        ],
        ..TraySnapshot::default()
    };
    assert_eq!(tray_counts(&snap).unseen, 5);
}

#[test]
fn row_icon_priority_and_labels() {
    let busy = TraySession {
        status: TrayStatus::Busy,
        has_error: true,
        ..session("a")
    };
    assert_eq!(row_icon(&busy), RowIcon::Busy);
    let retry = TraySession {
        status: TrayStatus::Retry,
        ..session("a")
    };
    assert_eq!(row_icon(&retry), RowIcon::Retry);
    let err = TraySession {
        has_error: true,
        unseen: 1,
        ..session("a")
    };
    assert_eq!(row_icon(&err), RowIcon::Error);
    let unseen = TraySession {
        unseen: 1,
        ..session("a")
    };
    assert_eq!(row_icon(&unseen), RowIcon::Unseen);
    assert_eq!(row_icon(&session("a")), RowIcon::Blank);

    let untitled = TraySession {
        title: "  ".into(),
        ..session("a")
    };
    assert_eq!(session_label(&untitled), "Untitled session");
    let long = TraySession {
        title: "x".repeat(60),
        subtitle: Some("y".repeat(60)),
        ..session("a")
    };
    assert_eq!(session_label(&long).chars().count(), 40);
    assert!(session_label(&long).ends_with('…'));
    assert_eq!(session_sublabel(&long).unwrap().chars().count(), 48);
    assert_eq!(session_sublabel(&session("a")), None);
}

#[test]
fn approval_labels() {
    assert_eq!(
        approval_label(&approval(ApprovalKind::Permission, "Fix tests", "Run bash")),
        "⛔ Fix tests — Run bash"
    );
    assert_eq!(
        approval_label(&approval(ApprovalKind::Question, " ", "")),
        "❓ Session — Question"
    );
    assert_eq!(
        approval_label(&approval(ApprovalKind::Permission, "", "")),
        "⛔ Session — Permission request"
    );
}

#[test]
fn truncate_and_overflow() {
    assert_eq!(truncate("  abc  ", 5), "abc");
    assert_eq!(truncate("abcdef", 5), "abcd…");
    assert_eq!(truncate("abcde", 5), "abcde");
    assert_eq!(truncate("héllo wörld", 6), "héllo…");
    let items: Vec<u32> = (0..10).collect();
    let (shown, rest) = split_overflow(&items, MAX_TRAY_SESSIONS);
    assert_eq!((shown.len(), rest.len()), (8, 2));
    assert_eq!(more_label(rest.len()), "2 more…");
    let (shown, rest) = split_overflow(&items[..3], MAX_TRAY_SESSIONS);
    assert_eq!((shown.len(), rest.len()), (3, 0));
}

#[test]
fn header_and_menu_key() {
    let mut snap = TraySnapshot::default();
    assert_eq!(tray_header(&snap), "PiChamber");
    snap.instance_name = " Work ".into();
    assert_eq!(tray_header(&snap), "Work");
    let before = menu_key(&snap);
    snap.sessions.push(session("s1"));
    let with_session = menu_key(&snap);
    assert_ne!(before, with_session);
    assert_eq!(with_session, menu_key(&snap.clone()));
    snap.sessions[0].unseen = 1;
    assert_ne!(with_session, menu_key(&snap));
}
