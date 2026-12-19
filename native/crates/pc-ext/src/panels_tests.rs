//! Ported from the `extension panels` block of
//! `lib/pi/event-reducer-extensions.test.ts` and the surface rules of
//! `ExtensionBlocks.test.tsx` (`ExtensionPanelSurface`, open actions).

use pc_protocol::payloads::PanelEventPayload;
use serde_json::{Value, json};

use super::*;
use crate::blocks::Block;
use crate::surface::{PanelAttention, parse_tool_view};

fn event(value: Value) -> PanelEventPayload {
    serde_json::from_value(value).unwrap()
}

fn crew(count: u32) -> Value {
    json!({
        "id": "crew", "title": "Crew", "count": count,
        "body": { "blocks": [{ "component": "items", "props": { "items": [{ "id": "run-1", "title": "scout" }] } }] },
    })
}

fn ids(store: &PanelStore) -> Vec<&str> {
    store.panels().iter().map(|p| p.id.as_str()).collect()
}

fn snapshot(list: Value) -> Vec<PanelPayload> {
    serde_json::from_value(list).unwrap()
}

#[test]
fn an_event_sets_replaces_and_removes_a_panel_by_id() {
    let mut store = PanelStore::new();
    assert!(store.apply_event(&event(json!({ "panel": crew(2) }))));
    assert!(store.apply_event(&event(
        json!({ "panel": { "id": "deploys", "title": "Deploys" } })
    )));
    assert!(store.apply_event(&event(json!({ "panel": crew(0) }))));
    // An update keeps its place; a new panel goes last.
    let summary: Vec<(&str, Option<u32>)> = store
        .panels()
        .iter()
        .map(|p| (p.id.as_str(), p.count))
        .collect();
    assert_eq!(summary, [("crew", Some(0)), ("deploys", None)]);
    assert!(matches!(
        store.panels()[0].blocks[0],
        Block::Items {
            layout: crate::blocks::ItemsLayout::List,
            ..
        }
    ));
    assert!(store.apply_event(&event(json!({ "id": "deploys", "removed": true }))));
    assert!(!store.apply_event(&event(json!({ "id": "never-there", "removed": true }))));
    assert!(!store.apply_event(&event(json!({ "removed": true }))));
    assert_eq!(ids(&store), ["crew"]);
}

#[test]
fn an_identical_event_changes_nothing() {
    let mut store = PanelStore::new();
    assert!(store.apply_event(&event(json!({ "panel": crew(2) }))));
    assert!(!store.apply_event(&event(json!({ "panel": crew(2) }))));
}

#[test]
fn a_header_only_update_keeps_the_blocks_this_client_has() {
    let mut store = PanelStore::new();
    store.apply_event(&event(json!({ "panel": crew(2) })));
    let blocks = store.get("crew").unwrap().blocks.clone();
    store.apply_event(&event(json!({
        "panel": { "id": "crew", "title": "Crew", "count": 1, "attention": "warning" }, "keepBody": true,
    })));
    let panel = store.get("crew").unwrap();
    assert_eq!(
        (panel.count, panel.attention),
        (Some(1), Some(PanelAttention::Warning))
    );
    assert_eq!(panel.blocks, blocks);
}

#[test]
fn an_html_panel_keeps_its_page_for_keep_html_and_keep_body_updates() {
    let page = "<p>Board</p>";
    let mut store = PanelStore::new();
    store.apply_event(&event(json!({ "panel": { "id": "board", "title": "Board", "body": { "html": page, "data": { "n": 1 } } } })));
    let panel = store.get("board").unwrap();
    assert_eq!(
        (
            panel.html.as_deref(),
            panel.data.clone(),
            panel.blocks.len()
        ),
        (Some(page), Some(json!({ "n": 1 })), 0)
    );

    store.apply_event(&event(json!({
        "panel": { "id": "board", "title": "Board", "body": { "data": { "n": 2 } } }, "keepHtml": true,
    })));
    let panel = store.get("board").unwrap();
    assert_eq!(
        (panel.html.as_deref(), panel.data.clone()),
        (Some(page), Some(json!({ "n": 2 })))
    );

    store.apply_event(&event(
        json!({ "panel": { "id": "board", "title": "Board", "count": 4 }, "keepBody": true }),
    ));
    let panel = store.get("board").unwrap();
    assert_eq!(
        (panel.html.as_deref(), panel.data.clone(), panel.count),
        (Some(page), Some(json!({ "n": 2 })), Some(4))
    );

    // Data for a page this client never got is dropped until the next snapshot.
    assert!(!store.apply_event(&event(json!({
        "panel": { "id": "other", "title": "Other", "body": { "data": 1 } }, "keepHtml": true,
    }))));
    assert_eq!(ids(&store), ["board"]);
}

#[test]
fn keep_body_without_a_previous_panel_stands_alone() {
    let mut store = PanelStore::new();
    assert!(store.apply_event(&event(
        json!({ "panel": { "id": "new", "title": "New", "count": 1 }, "keepBody": true })
    )));
    assert_eq!(store.get("new").unwrap().count, Some(1));
}

#[test]
fn a_panel_without_a_valid_id_or_title_is_ignored() {
    let mut store = PanelStore::new();
    assert!(!store.apply_event(&event(json!({ "panel": { "id": "Bad Id", "title": "X" } }))));
    assert!(!store.apply_event(&event(json!({ "panel": { "id": "ok", "title": "" } }))));
    assert!(!store.apply_event(&event(json!({}))));
    assert!(store.is_empty());
}

#[test]
fn a_snapshot_list_is_the_whole_set_and_a_snapshot_without_one_keeps_the_panels() {
    let mut store = PanelStore::new();
    store.apply_event(&event(
        json!({ "panel": { "id": "deploys", "title": "Deploys" } }),
    ));
    assert!(store.apply_snapshot(Some(&snapshot(json!([crew(1)])))));
    assert_eq!(ids(&store), ["crew"]);
    assert!(!store.apply_snapshot(None));
    assert_eq!(ids(&store), ["crew"]);
    assert!(store.apply_snapshot(Some(&[])));
    assert!(store.is_empty());
    assert!(!store.apply_snapshot(Some(&[])));
}

#[test]
fn a_snapshot_drops_entries_it_cannot_parse_and_merges_repeated_ids() {
    let mut store = PanelStore::new();
    store.apply_snapshot(Some(&snapshot(json!([
        { "id": "Bad Id", "title": "X" },
        { "id": "a", "title": "A" },
        { "id": "b", "title": "B" },
        { "id": "a", "title": "A2" },
    ]))));
    assert_eq!(
        store
            .panels()
            .iter()
            .map(|p| (p.id.as_str(), p.title.as_str()))
            .collect::<Vec<_>>(),
        [("a", "A2"), ("b", "B")]
    );
}

// ---- selection

#[test]
fn selection_is_per_session_and_rail_id() {
    let mut selection = PanelSelection::new();
    assert!(selection.select("s1", "ext:crew", Some("run-1")));
    assert!(!selection.select("s1", "ext:crew", Some("run-1")));
    assert_eq!(selection.get("s1", "ext:crew"), Some("run-1"));
    assert_eq!(selection.get("s2", "ext:crew"), None);
    assert_eq!(selection.get("s1", "ext:other"), None);
    assert!(selection.select("s1", "ext:crew", None));
    assert!(!selection.select("s1", "ext:crew", None));
    assert_eq!(selection.get("s1", "ext:crew"), None);
    selection.select("s1", "ext:a", Some("x"));
    selection.select("s2", "ext:a", Some("y"));
    selection.clear_session("s1");
    assert_eq!(
        (selection.get("s1", "ext:a"), selection.get("s2", "ext:a")),
        (None, Some("y"))
    );
}

// ---- the surface

fn panel_from(value: Value) -> ExtensionPanel {
    crate::surface::parse_panel_value(&value).unwrap()
}

#[test]
fn draws_the_live_panel_and_says_when_a_loaded_session_lacks_it() {
    let panel = panel_from(crew(1));
    assert!(matches!(
        resolve_surface(Some(&panel), true, None, false),
        SurfaceView::List { .. }
    ));
    assert_eq!(
        resolve_surface(None, true, None, false),
        SurfaceView::Absent
    );
    // Before the session is loaded nothing shows: panels are unknown, not absent.
    assert_eq!(
        resolve_surface(None, false, None, false),
        SurfaceView::Nothing
    );
    assert_eq!(ABSENT_TITLE, "Not running in this session");
}

#[test]
fn a_selected_row_shows_on_its_own_and_a_vanished_row_shows_the_list() {
    let panel = panel_from(crew(1));
    let SurfaceView::ItemDetail { item, .. } =
        resolve_surface(Some(&panel), true, Some("run-1"), false)
    else {
        panic!("expected the row");
    };
    assert_eq!(item.title, "scout");
    assert!(matches!(
        resolve_surface(Some(&panel), true, Some("gone"), false),
        SurfaceView::List { .. }
    ));
}

#[test]
fn the_badge_draws_above_the_list_only_where_asked() {
    let mut panel = panel_from(crew(1));
    panel.badge = Some("1 working".into());
    let SurfaceView::List { badge, .. } = resolve_surface(Some(&panel), true, None, false) else {
        panic!()
    };
    assert_eq!(badge, None);
    let SurfaceView::List { badge, .. } = resolve_surface(Some(&panel), true, None, true) else {
        panic!()
    };
    assert_eq!(badge, Some("1 working"));
}

#[test]
fn a_page_panel_fills_its_frame_and_the_badge_gives_way_to_the_back_bar() {
    let panel = panel_from(json!({
        "id": "board", "title": "Board", "badge": "2 open", "body": { "html": "<p>Board</p>", "data": [1] },
    }));
    let SurfaceView::Page {
        selected, badge, ..
    } = resolve_surface(Some(&panel), true, None, true)
    else {
        panic!()
    };
    assert_eq!((selected, badge), (None, Some("2 open")));
    let SurfaceView::Page {
        selected, badge, ..
    } = resolve_surface(Some(&panel), true, Some("row"), true)
    else {
        panic!()
    };
    assert_eq!((selected, badge), (Some("row"), None));
}

#[test]
fn a_panel_page_routes_its_open_calls() {
    assert_eq!(
        route_page_open("board", "board", Some("r"), true, true),
        PageOpen::SelectHere(Some("r".into()))
    );
    assert_eq!(
        route_page_open("board", "board", None, false, false),
        PageOpen::SelectHere(None)
    );
    assert_eq!(
        route_page_open("board", "crew", Some("r"), true, true),
        PageOpen::Open {
            panel: "crew".into(),
            item: Some("r".into())
        }
    );
    assert_eq!(
        route_page_open("board", "crew", None, true, false),
        PageOpen::Ignore
    );
    assert_eq!(
        route_page_open("board", "crew", None, false, true),
        PageOpen::Ignore
    );
}

// ---- opening

#[test]
fn panels_open_only_where_there_is_a_session_and_somewhere_to_show_them() {
    assert!(can_open_panels(Some("s"), Some("/repo"), false));
    assert!(can_open_panels(Some("s"), None, true));
    assert!(!can_open_panels(Some("s"), None, false));
    assert!(!can_open_panels(None, Some("/repo"), false));
    assert!(!can_open_panels(Some(""), Some("/repo"), true));
}

#[test]
fn opening_remembers_the_row_and_plans_a_tab_or_a_sheet() {
    let mut selection = PanelSelection::new();
    assert_eq!(
        plan_open_panel(
            &mut selection,
            Some("s1"),
            Some("/repo"),
            false,
            "crew",
            Some("run-1"),
            Some("Crew")
        ),
        Some(OpenPanelPlan::ContextTab {
            directory: "/repo".into(),
            rail_id: "ext:crew".into(),
            label: "Crew".into()
        })
    );
    assert_eq!(selection.get("s1", "ext:crew"), Some("run-1"));
    // The label falls back to the panel id; opening without a row goes back to the list.
    assert_eq!(
        plan_open_panel(
            &mut selection,
            Some("s1"),
            Some("/repo"),
            false,
            "crew",
            None,
            None
        ),
        Some(OpenPanelPlan::ContextTab {
            directory: "/repo".into(),
            rail_id: "ext:crew".into(),
            label: "crew".into()
        })
    );
    assert_eq!(selection.get("s1", "ext:crew"), None);
    assert_eq!(
        plan_open_panel(
            &mut selection,
            Some("s1"),
            None,
            true,
            "crew",
            Some("run-2"),
            Some("Crew")
        ),
        Some(OpenPanelPlan::Sheet {
            panel_id: "crew".into(),
            title: "Crew".into()
        })
    );
    assert_eq!(selection.get("s1", "ext:crew"), Some("run-2"));
    // No session: nothing happens. No folder on desktop: the row is remembered but no tab opens.
    assert_eq!(
        plan_open_panel(
            &mut selection,
            None,
            Some("/repo"),
            false,
            "x",
            Some("y"),
            None
        ),
        None
    );
    assert_eq!(
        plan_open_panel(
            &mut selection,
            Some("s1"),
            None,
            false,
            "other",
            Some("r"),
            None
        ),
        None
    );
    assert_eq!(selection.get("s1", "ext:other"), Some("r"));
}

fn tool_view(panel: bool) -> ExtensionToolView {
    let open = if panel {
        json!({ "panel": "crew", "item": "run-1" })
    } else {
        json!(null)
    };
    parse_tool_view(&json!({ "pichamber": {
        "view": { "title": "Crew", "blocks": [{ "component": "items", "props": { "items": [{ "id": "run-1", "title": "scout" }] } }] },
        "open": open,
    } }))
    .unwrap()
}

#[test]
fn open_in_panel_shows_only_while_the_session_has_the_panel_and_not_on_phones() {
    let view = tool_view(true);
    assert_eq!(
        tool_view_header_link(&view, true, true, false),
        Some(("crew", Some("run-1")))
    );
    // The session no longer has it.
    assert_eq!(tool_view_header_link(&view, true, false, false), None);
    // Phones have no side panel: the rows open the sheet instead.
    assert_eq!(tool_view_header_link(&view, true, true, true), None);
    assert_eq!(tool_view_row_panel(&view, true, true), Some("crew"));
    assert_eq!(tool_view_row_panel(&view, true, false), None);
    assert_eq!(tool_view_row_panel(&view, false, true), None);
    // No panel target, no link.
    let plain = tool_view(false);
    assert_eq!(tool_view_header_link(&plain, true, true, false), None);
    assert_eq!(tool_view_row_panel(&plain, true, true), None);
}

#[test]
fn a_tool_view_page_may_open_any_panel_the_session_runs() {
    assert_eq!(
        tool_view_page_open("crew", Some("r"), true, true),
        Some(("crew".into(), Some("r".into())))
    );
    assert_eq!(tool_view_page_open("crew", None, true, false), None);
    assert_eq!(tool_view_page_open("crew", None, false, true), None);
}

#[test]
fn a_store_reads_the_panels_pc_sync_keeps() {
    let mut raw = pc_sync::OrderedMap::new();
    for (id, title) in [("zeta", "Z"), ("alpha", "A")] {
        raw.insert(
            id.to_owned(),
            serde_json::from_value(json!({ "id": id, "title": title })).unwrap(),
        );
    }
    let store = PanelStore::from_payloads(&raw);
    assert_eq!(ids(&store), ["zeta", "alpha"]);
}
