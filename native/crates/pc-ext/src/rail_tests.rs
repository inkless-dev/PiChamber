//! Ported from `lib/surfaces/panels.test.ts`.

use super::*;

fn live(id: &str) -> ExtensionPanel {
    ExtensionPanel {
        id: id.into(),
        title: id.to_uppercase(),
        icon: None,
        badge: None,
        count: None,
        attention: None,
        blocks: vec![],
        html: None,
        data: None,
    }
}

fn agents(available: bool) -> NativeRailPanel {
    NativeRailPanel {
        rail_id: "plugin:subagents/agents".into(),
        label: "Agents".into(),
        icon: "robot-2".into(),
        description: "Sub-agent runs".into(),
        available,
    }
}

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

fn ids(entries: &[RailPanelEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.rail_id.as_str()).collect()
}

fn build(
    native: &[NativeRailPanel],
    live: &[ExtensionPanel],
    rail_order: &[&str],
    hidden: &[&str],
    showing: Option<(&str, &str)>,
) -> RailPanels {
    let showing = showing.map(|(id, label)| Showing {
        rail_id: id.into(),
        label: Some(label.into()),
    });
    build_rail_panels(&BuildRailPanelsOptions {
        native,
        live,
        rail_order: &strings(rail_order),
        hidden: &strings(hidden),
        showing: showing.as_ref(),
    })
}

#[test]
fn rail_ids_name_extension_and_native_panels() {
    assert_eq!(
        parse_rail_panel_id(Some("ext:crew")),
        Some(RailPanelRef::Extension {
            panel_id: "crew".into()
        })
    );
    assert_eq!(
        parse_rail_panel_id(Some("plugin:subagents/agents")),
        Some(RailPanelRef::Native {
            plugin_id: "subagents".into(),
            panel_id: "agents".into()
        })
    );
    assert_eq!(parse_rail_panel_id(Some("git")), None);
    assert_eq!(parse_rail_panel_id(Some("ext:")), None);
    assert_eq!(parse_rail_panel_id(Some("plugin:subagents/")), None);
    assert_eq!(parse_rail_panel_id(Some("plugin:/agents")), None);
    assert_eq!(parse_rail_panel_id(Some("plugin:nopanel")), None);
    assert_eq!(parse_rail_panel_id(None), None);
    assert_eq!(extension_rail_id("crew"), "ext:crew");
    assert_eq!(
        native_rail_id("subagents", "agents"),
        "plugin:subagents/agents"
    );
    assert!(is_rail_panel_id("ext:a") && !is_rail_panel_id("git"));
}

#[test]
fn a_hidden_native_panel_moves_to_the_overflow_unless_it_is_showing() {
    let hidden = ["plugin:subagents/agents"];
    let result = build(&[agents(true)], &[], &[], &hidden, None);
    assert!(result.rail.is_empty());
    assert_eq!(ids(&result.overflow), ["plugin:subagents/agents"]);
    let open = build(
        &[agents(true)],
        &[],
        &[],
        &hidden,
        Some(("plugin:subagents/agents", "Agents")),
    );
    assert_eq!(ids(&open.rail), ["plugin:subagents/agents"]);
}

#[test]
fn a_native_panel_shows_with_content_or_while_it_is_showing() {
    assert!(build(&[agents(false)], &[], &[], &[], None).rail.is_empty());
    assert_eq!(
        ids(&build(&[agents(true)], &[], &[], &[], None).rail),
        ["plugin:subagents/agents"]
    );
    let result = build(
        &[agents(false)],
        &[],
        &[],
        &[],
        Some(("plugin:subagents/agents", "Agents")),
    );
    assert_eq!(result.rail[0].rail_id, "plugin:subagents/agents");
    assert!(result.rail[0].absent);
    assert_eq!(result.rail[0].description, "Not running in this session");
}

#[test]
fn a_session_without_sub_agent_runs_drops_agents_though_another_session_left_its_tab_open() {
    // Tabs are per folder; only the panel showing now pins a rail item.
    assert!(build(&[agents(false)], &[], &[], &[], None).rail.is_empty());
    let result = build(&[agents(false)], &[], &[], &[], Some(("ext:crew", "Crew")));
    assert_eq!(ids(&result.rail), ["ext:crew"]);
}

#[test]
fn extension_panels_past_the_limit_and_hidden_ones_go_to_the_overflow() {
    let panels: Vec<ExtensionPanel> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .map(|id| live(id))
        .collect();
    let result = build(&[], &panels, &[], &["ext:b"], None);
    assert_eq!(ids(&result.rail), ["ext:a", "ext:c", "ext:d", "ext:e"]);
    assert_eq!(result.rail.len(), MAX_EXTENSION_RAIL_ITEMS);
    assert_eq!(ids(&result.overflow), ["ext:b", "ext:f"]);
}

#[test]
fn the_showing_panel_stays_on_the_rail_when_hidden_or_when_this_session_does_not_run_it() {
    let a = [live("a")];
    let hidden_showing = build(&[], &a, &[], &["ext:a"], Some(("ext:a", "A")));
    assert_eq!(
        hidden_showing
            .rail
            .iter()
            .map(|p| (p.rail_id.as_str(), p.absent))
            .collect::<Vec<_>>(),
        [("ext:a", false)]
    );
    let gone = build(&[], &a, &[], &[], Some(("ext:gone", "Gone")));
    assert_eq!(
        gone.rail
            .iter()
            .map(|p| (p.rail_id.as_str(), p.label.as_str()))
            .collect::<Vec<_>>(),
        [("ext:a", "A"), ("ext:gone", "Gone")]
    );
    assert_eq!(gone.rail[1].description, "Not running in this session");
    assert!(gone.rail[1].absent);
    // Not showing: a hidden panel goes to the overflow, and one the session lacks is gone.
    let idle = build(&[], &a, &[], &["ext:a"], None);
    assert!(idle.rail.is_empty());
    assert_eq!(ids(&idle.overflow), ["ext:a"]);
}

#[test]
fn a_hidden_panel_the_session_does_not_run_is_still_listed_so_it_can_be_shown_again() {
    let result = build(
        &[agents(false)],
        &[live("a")],
        &[],
        &[
            "ext:a",
            "ext:gone",
            "plugin:subagents/agents",
            "plugin:removed/panel",
            "git",
        ],
        None,
    );
    assert!(result.rail.is_empty());
    assert_eq!(ids(&result.overflow), ["ext:a"]);
    assert_eq!(
        result
            .hidden_elsewhere
            .iter()
            .map(|p| (p.rail_id.as_str(), p.label.as_str(), p.native, p.absent))
            .collect::<Vec<_>>(),
        [
            ("ext:gone", "gone", false, true),
            ("plugin:subagents/agents", "Agents", true, true)
        ]
    );
}

#[test]
fn saved_rail_order_places_panels_native_or_not_and_unplaced_ones_follow_in_their_own_order() {
    let panels = [live("a"), live("b"), live("c")];
    let result = build(
        &[agents(true)],
        &panels,
        &["git", "ext:c", "plugin:subagents/agents", "ext:gone"],
        &[],
        None,
    );
    assert_eq!(
        ids(&result.rail),
        ["ext:c", "plugin:subagents/agents", "ext:a", "ext:b"]
    );
}

#[test]
fn carries_count_and_attention_and_falls_back_to_the_puzzle_icon() {
    let mut panel = live("a");
    panel.count = Some(3);
    panel.attention = Some(PanelAttention::Error);
    panel.icon = Some("not-an-icon".into());
    panel.badge = Some("3 left".into());
    let result = build(&[], &[panel], &[], &[], None);
    let entry = &result.rail[0];
    assert_eq!(entry.count, Some(3));
    assert_eq!(entry.attention, Some(PanelAttention::Error));
    assert_eq!(entry.icon, "puzzle");
    assert_eq!(entry.description, "3 left");
    assert_eq!(entry.badge.as_deref(), Some("3 left"));
    assert!(!entry.native);
    assert_eq!(live_description(&live("b")), "Extension panel");
}

fn live_description(panel: &ExtensionPanel) -> String {
    build(&[], std::slice::from_ref(panel), &[], &[], None).rail[0]
        .description
        .clone()
}

#[test]
fn the_overflow_carries_the_worst_attention_to_the_extensions_item() {
    let mut warn = live("a");
    warn.attention = Some(PanelAttention::Warning);
    let mut err = live("b");
    err.attention = Some(PanelAttention::Error);
    let result = build(&[], &[warn.clone(), err], &[], &["ext:a", "ext:b"], None);
    assert_eq!(result.overflow_attention(), Some(PanelAttention::Error));
    let result = build(&[], &[warn], &[], &["ext:a"], None);
    assert_eq!(result.overflow_attention(), Some(PanelAttention::Warning));
    assert_eq!(
        build(&[], &[live("c")], &[], &[], None).overflow_attention(),
        None
    );
}

#[test]
fn only_an_open_extension_panel_tab_is_showing() {
    let tabs = vec![
        ContextTab {
            id: "t1".into(),
            mode: "chat".into(),
            target_path: None,
            label: None,
        },
        ContextTab {
            id: "t2".into(),
            mode: EXTENSION_PANEL_MODE.into(),
            target_path: Some("ext:crew".into()),
            label: Some("Crew".into()),
        },
        ContextTab {
            id: "t3".into(),
            mode: EXTENSION_PANEL_MODE.into(),
            target_path: Some(String::new()),
            label: None,
        },
    ];
    assert_eq!(
        showing_rail_panel(true, &tabs, Some("t2")),
        Some(Showing {
            rail_id: "ext:crew".into(),
            label: Some("Crew".into())
        })
    );
    assert_eq!(showing_rail_panel(false, &tabs, Some("t2")), None);
    assert_eq!(showing_rail_panel(true, &tabs, Some("t1")), None);
    assert_eq!(showing_rail_panel(true, &tabs, Some("t3")), None);
    assert_eq!(showing_rail_panel(true, &tabs, Some("missing")), None);
    assert_eq!(showing_rail_panel(true, &tabs, None), None);
}

#[test]
fn reorder_moves_within_the_group_and_keeps_ids_outside_it() {
    assert_eq!(
        reorder_rail_group(
            &strings(&["git", "ext:gone", "ext:a"]),
            &strings(&["ext:a", "ext:b"]),
            "ext:b",
            "ext:a"
        ),
        Some(strings(&["git", "ext:gone", "ext:b", "ext:a"]))
    );
    assert_eq!(
        reorder_rail_group(&[], &strings(&["ext:a"]), "ext:a", "ext:x"),
        None
    );
    assert_eq!(
        reorder_rail_group(&[], &strings(&["ext:a"]), "ext:a", "ext:a"),
        None
    );
}

#[test]
fn an_absent_panel_between_two_present_ones_keeps_its_place() {
    assert_eq!(
        reorder_rail_group(
            &strings(&["ext:a", "ext:gone", "ext:b"]),
            &strings(&["ext:a", "ext:b"]),
            "ext:b",
            "ext:a"
        ),
        Some(strings(&["ext:b", "ext:gone", "ext:a"]))
    );
}

#[test]
fn group_ids_the_saved_order_lacked_go_last() {
    assert_eq!(
        reorder_rail_group(
            &strings(&["x"]),
            &strings(&["ext:a", "ext:b"]),
            "ext:a",
            "ext:b"
        ),
        Some(strings(&["x", "ext:b", "ext:a"]))
    );
}
