//! Ported from `lib/pi/extension-blocks.test.ts` and the parsing halves of
//! `components/extensions/ExtensionBlocks.test.tsx` (the render assertions
//! become assertions on the data a view draws from).

use serde_json::{Value, json};

use super::*;
use crate::actions::{ActionKind, OpenTarget};

fn items_of(block: &Block) -> &[Item] {
    match block {
        Block::Items { items, .. } => items,
        other => panic!("expected items, got {other:?}"),
    }
}

#[test]
fn keeps_card_components_and_parses_section_items_and_actions() {
    let blocks = parse_blocks(&json!([
        { "component": "markdown", "props": { "body": "Hello" } },
        {
            "component": "section",
            "props": {
                "title": "Working",
                "count": 2,
                "blocks": [{
                    "component": "items",
                    "props": {
                        "layout": "cards",
                        "items": [
                            { "id": "run-1", "title": "scout", "status": { "label": "Working", "tone": "info" }, "progress": 1.4, "detail": [{ "component": "code", "props": { "code": "ls" } }] },
                            { "id": "run-1", "title": "duplicate id" },
                            { "id": "Bad Id", "title": "bad id" },
                            { "id": "run-2", "title": "" },
                        ],
                    },
                }],
            },
        },
        { "component": "actions", "props": { "actions": [{ "label": "Open", "open": { "panel": "crew", "item": "run-1" } }, { "label": "Rerun", "command": "crew-rerun", "args": "7f2a" }] } },
    ]));
    let names: Vec<&str> = blocks.iter().map(Block::component).collect();
    assert_eq!(names, ["markdown", "section", "actions"]);

    let Block::Section {
        title,
        count,
        collapsed,
        blocks: inner,
    } = &blocks[1]
    else {
        panic!("expected a section")
    };
    assert_eq!(
        (title.as_str(), *count, *collapsed),
        ("Working", Some(2), false)
    );
    let Block::Items { layout, items } = &inner[0] else {
        panic!("expected items")
    };
    assert_eq!(*layout, ItemsLayout::Cards);
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["run-1"]);
    assert_eq!(items[0].progress, Some(1.0));
    assert_eq!(items[0].detail.as_ref().unwrap()[0].component(), "code");

    let Block::Actions { actions } = &blocks[2] else {
        panic!("expected actions")
    };
    assert_eq!(actions.len(), 2);
    assert_eq!(
        actions[0].kind,
        ActionKind::Open(OpenTarget {
            panel: "crew".into(),
            item: Some("run-1".into())
        })
    );
    assert_eq!(actions[0].label, "Open");
    let ActionKind::Command(command) = &actions[1].kind else {
        panic!()
    };
    assert_eq!(
        (command.command.as_str(), command.args.as_deref()),
        ("crew-rerun", Some("7f2a"))
    );
}

#[test]
fn an_unknown_component_becomes_one_placeholder_and_the_rest_still_parse() {
    let blocks = parse_blocks(&json!([
        { "component": "chart", "props": {} },
        { "component": "badges", "props": { "items": [{ "label": "ok", "tone": "success" }] } },
        "not a block",
    ]));
    assert_eq!(
        blocks,
        vec![
            Block::Unknown {
                name: "chart".into()
            },
            Block::Badges {
                items: vec![Badge {
                    label: "ok".into(),
                    tone: Tone::Success
                }]
            },
        ]
    );
    assert_eq!(
        Block::unknown_text("chart"),
        "Needs a newer PiChamber to show \"chart\""
    );
}

#[test]
fn a_known_card_with_unusable_props_also_becomes_a_placeholder() {
    // `kv` with no rows cannot draw; React reports it as unknown.
    let blocks = parse_blocks(&json!([{ "component": "kv", "props": { "rows": [] } }]));
    assert_eq!(blocks, vec![Block::Unknown { name: "kv".into() }]);
    // A section without a title and an items block without items drop silently.
    let blocks = parse_blocks(&json!([
        { "component": "section", "props": { "blocks": [] } },
        { "component": "items", "props": {} },
        { "component": "actions", "props": { "actions": [] } },
        { "component": "" },
        { "props": {} },
    ]));
    assert!(blocks.is_empty());
}

#[test]
fn unknown_names_are_cut_to_forty_characters() {
    let blocks = parse_blocks(&json!([{ "component": "x".repeat(60) }]));
    assert_eq!(
        blocks,
        vec![Block::Unknown {
            name: "x".repeat(40)
        }]
    );
}

#[test]
fn non_arrays_parse_to_nothing() {
    assert!(parse_blocks(&json!({})).is_empty());
    assert!(parse_blocks(&Value::Null).is_empty());
}

#[test]
fn counts_blocks_through_sections_and_stops_nesting_past_the_depth_limit() {
    let many: Vec<Value> = (0..MAX_EXTENSION_BLOCKS + 50)
        .map(|_| json!({ "component": "markdown", "props": { "body": "x" } }))
        .collect();
    assert_eq!(
        parse_blocks(&Value::Array(many)).len(),
        MAX_EXTENSION_BLOCKS
    );

    fn nest(depth: usize) -> Value {
        if depth == 0 {
            json!({ "component": "markdown", "props": { "body": "deep" } })
        } else {
            json!({ "component": "section", "props": { "title": format!("level {depth}"), "blocks": [nest(depth - 1)] } })
        }
    }
    fn sections(block: &Block) -> usize {
        match block {
            Block::Section { blocks, .. } => 1 + blocks.first().map_or(0, sections),
            _ => 0,
        }
    }
    let top = parse_blocks(&json!([nest(5)]));
    // Four levels of blocks: the fourth section's own blocks are past the limit.
    assert_eq!(sections(&top[0]), 4);
}

#[test]
fn nested_blocks_spend_the_same_budget() {
    // 150 markdown + a section holding 100 more: only 49 of those fit.
    let mut list: Vec<Value> = (0..150)
        .map(|_| json!({ "component": "markdown", "props": { "body": "x" } }))
        .collect();
    let inner: Vec<Value> = (0..100)
        .map(|_| json!({ "component": "markdown", "props": { "body": "y" } }))
        .collect();
    list.push(json!({ "component": "section", "props": { "title": "S", "blocks": inner } }));
    let blocks = parse_blocks(&Value::Array(list));
    let Block::Section { blocks: inner, .. } = &blocks[150] else {
        panic!()
    };
    assert_eq!(inner.len(), 49);
}

#[test]
fn reads_an_items_icon_number_and_status_state_filling_in_what_a_state_implies() {
    let blocks = parse_blocks(&json!([{
        "component": "items",
        "props": {
            "items": [
                { "id": "a", "title": "scout", "icon": { "provider": "anthropic" }, "number": 1, "status": { "state": "done" } },
                { "id": "b", "title": "tester", "icon": "robot-2", "number": 2, "status": { "state": "working", "label": "Reading", "tone": "warning" } },
                { "id": "c", "title": "odd", "icon": "Not An Icon", "number": -1, "status": { "state": "exploded" } },
            ],
        },
    }]));
    let items = items_of(&blocks[0]);
    assert_eq!(items[0].icon, Some(ItemIcon::Provider("anthropic".into())));
    assert_eq!(items[0].number, Some(1));
    assert_eq!(
        items[0].status,
        Some(ItemStatus {
            label: "Done".into(),
            tone: Tone::Success,
            state: Some(ItemState::Done)
        })
    );
    assert_eq!(items[1].icon, Some(ItemIcon::Name("robot-2".into())));
    assert_eq!(items[1].number, Some(2));
    assert_eq!(
        items[1].status,
        Some(ItemStatus {
            label: "Reading".into(),
            tone: Tone::Warning,
            state: Some(ItemState::Working)
        })
    );
    assert_eq!(
        items[2],
        Item {
            id: "c".into(),
            title: "odd".into(),
            ..Item::default()
        }
    );
}

#[test]
fn draws_at_most_500_items_in_a_body_across_blocks() {
    let rows = |prefix: &str| {
        let items: Vec<Value> = (0..200)
            .map(|i| json!({ "id": format!("{prefix}{i}"), "title": "Run" }))
            .collect();
        json!({ "component": "items", "props": { "items": items } })
    };
    let blocks = parse_blocks(&json!([rows("a"), rows("b"), rows("c")]));
    let counts: Vec<usize> = blocks.iter().map(|b| items_of(b).len()).collect();
    assert_eq!(counts, [200, 200, 100]);
}

#[test]
fn one_items_block_reads_at_most_200_rows() {
    let items: Vec<Value> = (0..250)
        .map(|i| json!({ "id": format!("r{i}"), "title": "Run" }))
        .collect();
    let blocks = parse_blocks(&json!([{ "component": "items", "props": { "items": items } }]));
    assert_eq!(items_of(&blocks[0]).len(), 200);
}

// ---- ExtensionBlocks.test.tsx

#[test]
fn a_runs_steps_keep_tools_text_failed_and_working_marks() {
    let blocks = parse_blocks(&json!([{
        "component": "steps",
        "props": {
            "steps": [
                { "kind": "text", "text": "Looking at the test first." },
                { "kind": "tool", "text": "$ npm test", "state": "failed" },
                { "kind": "tool", "text": "read src/app.ts", "state": "working" },
                { "kind": "tool", "text": "  " },
                "A plain string reads as text",
            ],
        },
    }]));
    let Block::Steps { steps } = &blocks[0] else {
        panic!()
    };
    // The blank step is dropped: four list items.
    assert_eq!(steps.len(), 4);
    assert_eq!(
        steps[0],
        Step {
            kind: StepKind::Text,
            text: "Looking at the test first.".into(),
            state: None
        }
    );
    assert_eq!(steps[1].state, Some(StepState::Failed));
    assert_eq!(steps[1].kind, StepKind::Tool);
    assert_eq!(steps[2].state, Some(StepState::Working));
    assert_eq!(
        steps[3],
        Step {
            kind: StepKind::Text,
            text: "A plain string reads as text".into(),
            state: None
        }
    );
}

#[test]
fn long_runs_keep_their_latest_200_steps_and_cut_long_text() {
    let steps: Vec<Value> = (0..250)
        .map(|i| json!({ "kind": "tool", "text": format!("step {i}") }))
        .collect();
    let blocks = parse_blocks(&json!([{ "component": "steps", "props": { "steps": steps } }]));
    let Block::Steps { steps } = &blocks[0] else {
        panic!()
    };
    assert_eq!(steps.len(), 200);
    assert_eq!(steps[0].text, "step 50");
    let long =
        parse_blocks(&json!([{ "component": "steps", "props": { "steps": ["x".repeat(2_500)] } }]));
    let Block::Steps { steps } = &long[0] else {
        panic!()
    };
    assert_eq!(steps[0].text.chars().count(), 2_001);
    assert!(steps[0].text.ends_with('…'));
}

#[test]
fn sections_items_actions_and_a_placeholder_for_an_unknown_component() {
    let blocks = parse_blocks(&json!([
        {
            "component": "section",
            "props": {
                "title": "Working", "count": 1,
                "blocks": [{
                    "component": "items",
                    "props": { "layout": "cards", "items": [{
                        "id": "run-1", "title": "scout", "description": "Map the auth flow",
                        "status": { "label": "Working", "tone": "info" },
                        "step": "read src/auth.ts", "progress": 0.5, "meta": "0:42",
                    }] },
                }],
            },
        },
        { "component": "actions", "props": { "actions": [{ "label": "Rerun", "command": "crew-rerun" }] } },
        { "component": "chart", "props": {} },
    ]));
    let Block::Section { blocks: inner, .. } = &blocks[0] else {
        panic!()
    };
    let item = &items_of(&inner[0])[0];
    assert_eq!(item.description.as_deref(), Some("Map the auth flow"));
    assert_eq!(item.step.as_deref(), Some("read src/auth.ts"));
    assert_eq!(item.meta.as_deref(), Some("0:42"));
    // The progress bar reads 50.
    assert_eq!(progress_percent(item.progress.unwrap(), 1.0), 50);
    assert_eq!(item_label(item), "scout: Working");
    assert!(matches!(blocks[1], Block::Actions { .. }));
    assert_eq!(
        blocks[2],
        Block::Unknown {
            name: "chart".into()
        }
    );
}

#[test]
fn an_items_tile_number_and_status_icon() {
    let blocks = parse_blocks(&json!([{
        "component": "items",
        "props": {
            "layout": "cards",
            "items": [
                { "id": "a", "title": "scout", "number": 1, "icon": { "provider": "anthropic" }, "status": { "state": "done" } },
                { "id": "b", "title": "tester", "number": 2, "icon": { "provider": "acme" }, "status": { "state": "working" } },
                { "id": "c", "title": "plain", "icon": "not-an-icon", "status": { "label": "Queued", "tone": "info" } },
            ],
        },
    }]));
    let items = items_of(&blocks[0]);
    assert_eq!(item_label(&items[0]), "scout, 1: Done");
    assert_eq!(
        status_mark(items[0].status.as_ref().unwrap()),
        StatusMark::Icon("check")
    );
    // Working draws the app's working mark, never a spinner, in the muted color.
    let working = items[1].status.as_ref().unwrap();
    assert_eq!(status_mark(working), StatusMark::Working);
    assert_eq!(status_text_token(working), "muted-foreground");
    // A status without a state keeps its dot in its tone.
    let queued = items[2].status.as_ref().unwrap();
    assert_eq!(status_mark(queued), StatusMark::Dot);
    assert_eq!(status_text_token(queued), "status-info");
    // An unknown icon name parses (the pattern allows it) but draws no tile.
    let Some(ItemIcon::Name(name)) = &items[2].icon else {
        panic!()
    };
    assert!(!crate::icons::is_known_icon(Some(name)));
    // Provider tiles without a logo show their first letter.
    let Some(ItemIcon::Provider(provider)) = &items[1].icon else {
        panic!()
    };
    assert_eq!(provider.chars().next(), Some('a'));
}

#[test]
fn rows_with_a_detail_view_are_the_pressable_ones() {
    let blocks = parse_blocks(&json!([{
        "component": "items",
        "props": { "items": [
            { "id": "a", "title": "With detail", "detail": [{ "component": "markdown", "props": { "body": "x" } }] },
            { "id": "b", "title": "Plain" },
            { "id": "c", "title": "Empty detail", "detail": [] },
        ] },
    }]));
    let items = items_of(&blocks[0]);
    assert!(items[0].has_detail());
    assert!(!items[1].has_detail());
    assert!(!items[2].has_detail());
    assert_eq!(items[2].detail, None);
}

#[test]
fn find_item_searches_sections() {
    let blocks = parse_blocks(&json!([
        { "component": "items", "props": { "items": [{ "id": "top", "title": "Top" }] } },
        { "component": "section", "props": { "title": "S", "blocks": [
            { "component": "items", "props": { "items": [{ "id": "deep", "title": "Deep" }] } },
        ] } },
    ]));
    assert_eq!(
        find_item(&blocks, "deep").map(|i| i.title.as_str()),
        Some("Deep")
    );
    assert_eq!(
        find_item(&blocks, "top").map(|i| i.title.as_str()),
        Some("Top")
    );
    assert!(find_item(&blocks, "nope").is_none());
}

// ---- card components (extension-ui.test.ts rules)

fn card(component: &str, props: Value) -> Option<Block> {
    parse_card_props(component, props.as_object().unwrap())
}

#[test]
fn markdown_reads_body_or_text() {
    assert_eq!(
        card("markdown", json!({ "body": "a" })),
        Some(Block::Markdown { body: "a".into() })
    );
    assert_eq!(
        card("markdown", json!({ "text": "b" })),
        Some(Block::Markdown { body: "b".into() })
    );
    assert_eq!(
        card("markdown", json!({ "body": "" })),
        Some(Block::Markdown {
            body: String::new()
        })
    );
    assert_eq!(card("markdown", json!({})), None);
}

#[test]
fn kv_and_list_rows() {
    let Some(Block::Kv { rows }) = card(
        "kv",
        json!({ "rows": [
        { "label": "a", "value": "1", "tone": "success" },
        { "label": "b" },
        { "label": "c", "tone": null },
        { "value": "no label" },
        "junk",
    ] }),
    ) else {
        panic!()
    };
    assert_eq!(
        rows,
        vec![
            Row {
                label: "a".into(),
                value: "1".into(),
                tone: Some(Tone::Success)
            },
            Row {
                label: "b".into(),
                value: String::new(),
                tone: None
            },
            Row {
                label: "c".into(),
                value: String::new(),
                tone: Some(Tone::Neutral)
            },
        ]
    );
    assert_eq!(card("kv", json!({ "rows": [] })), None);
    // `items ?? rows`.
    let Some(Block::List { items }) = card("list", json!({ "rows": [{ "label": "r" }] })) else {
        panic!()
    };
    assert_eq!(items[0].label, "r");
    let Some(Block::List { items }) = card(
        "list",
        json!({ "items": [{ "label": "i" }], "rows": [{ "label": "r" }] }),
    ) else {
        panic!()
    };
    assert_eq!(items[0].label, "i");
    let Some(Block::List { items }) =
        card("list", json!({ "items": null, "rows": [{ "label": "r" }] }))
    else {
        panic!()
    };
    assert_eq!(items[0].label, "r");
}

#[test]
fn table_columns_drop_blanks_and_rows_are_cut_to_the_column_count() {
    let Some(Block::Table { columns, rows }) = card(
        "table",
        json!({
            "columns": ["a", 3, "", "b"],
            "rows": [["1", "2", "3"], "bad", [1, "x"], []],
        }),
    ) else {
        panic!()
    };
    assert_eq!(columns, ["a", "b"]);
    assert_eq!(
        rows,
        vec![vec!["1", "2"], vec!["", "x"], Vec::<&str>::new()]
    );
    assert_eq!(
        card("table", json!({ "columns": [], "rows": [["x"]] })),
        None
    );
    assert_eq!(
        card("table", json!({ "columns": ["a"], "rows": ["bad"] })),
        None
    );
    assert_eq!(card("table", json!({ "columns": ["a"] })), None);
    let many: Vec<Value> = (0..250).map(|_| json!(["x"])).collect();
    let Some(Block::Table { rows, .. }) = card("table", json!({ "columns": ["a"], "rows": many }))
    else {
        panic!()
    };
    assert_eq!(rows.len(), 200);
}

#[test]
fn progress_defaults_and_percent() {
    assert_eq!(
        card("progress", json!({ "value": 40 })),
        Some(Block::Progress {
            label: None,
            value: 40.0,
            max: 100.0
        })
    );
    assert_eq!(
        card("progress", json!({ "value": 1, "max": 0, "label": "L" })),
        Some(Block::Progress {
            label: Some("L".into()),
            value: 1.0,
            max: 100.0
        })
    );
    assert_eq!(card("progress", json!({ "value": "40" })), None);
    assert_eq!(progress_percent(40.0, 100.0), 40);
    assert_eq!(progress_percent(150.0, 100.0), 100);
    assert_eq!(progress_percent(-5.0, 100.0), 0);
    assert_eq!(progress_percent(1.0, 3.0), 33);
}

#[test]
fn badges_accept_strings_and_records_and_cap_at_24() {
    let Some(Block::Badges { items }) = card(
        "badges",
        json!({ "items": [
        "plain", { "label": "ok", "tone": "success" }, { "label": "" }, "", { "tone": "error" }, 4,
    ] }),
    ) else {
        panic!()
    };
    assert_eq!(
        items,
        vec![
            Badge {
                label: "plain".into(),
                tone: Tone::Neutral
            },
            Badge {
                label: "ok".into(),
                tone: Tone::Success
            },
        ]
    );
    let many: Vec<Value> = (0..30).map(|i| json!(format!("b{i}"))).collect();
    let Some(Block::Badges { items }) = card("badges", json!({ "items": many })) else {
        panic!()
    };
    assert_eq!(items.len(), 24);
    assert_eq!(card("badges", json!({ "items": [] })), None);
}

#[test]
fn code_needs_its_code() {
    assert_eq!(
        card("code", json!({ "code": "ls", "language": "sh" })),
        Some(Block::Code {
            language: Some("sh".into()),
            code: "ls".into()
        })
    );
    assert_eq!(card("code", json!({ "language": "sh" })), None);
    assert_eq!(card("nope", json!({})), None);
}

#[test]
fn section_options() {
    let blocks = parse_blocks(&json!([
        { "component": "section", "props": { "title": "  Spaced \n title ", "count": 2.5, "collapsed": true } },
        { "component": "section", "props": { "title": "B", "count": -3, "collapsed": false } },
        { "component": "section", "props": { "title": "C", "collapsed": "yes" } },
    ]));
    assert_eq!(
        blocks,
        vec![
            Block::Section {
                title: "Spaced title".into(),
                count: Some(3),
                collapsed: true,
                blocks: vec![]
            },
            Block::Section {
                title: "B".into(),
                count: Some(0),
                collapsed: false,
                blocks: vec![]
            },
            Block::Section {
                title: "C".into(),
                count: None,
                collapsed: false,
                blocks: vec![]
            },
        ]
    );
}

#[test]
fn item_text_is_clipped_and_numbers_are_checked() {
    let blocks = parse_blocks(&json!([{
        "component": "items",
        "props": { "items": [{
            "id": "a", "title": "T".repeat(100), "description": "d\n\td", "meta": "m".repeat(50),
            "step": "s".repeat(130), "number": 10_000, "progress": -1,
            "status": { "label": "L".repeat(30), "tone": "loud" },
        }, {
            "id": "b", "title": "B", "number": 1.5, "status": { "tone": "success" },
        }] },
    }]));
    let items = items_of(&blocks[0]);
    assert_eq!(items[0].title.chars().count(), 80);
    assert_eq!(items[0].description.as_deref(), Some("d d"));
    assert_eq!(items[0].meta.as_ref().unwrap().chars().count(), 40);
    assert_eq!(items[0].step.as_ref().unwrap().chars().count(), 120);
    assert_eq!(items[0].number, None);
    assert_eq!(items[0].progress, Some(0.0));
    let status = items[0].status.as_ref().unwrap();
    assert_eq!(
        (status.label.chars().count(), status.tone, status.state),
        (24, Tone::Neutral, None)
    );
    // A fractional number is dropped; a status with neither label nor state is dropped.
    assert_eq!(items[1].number, None);
    assert_eq!(items[1].status, None);
    // The row's middle column falls back from description to step.
    assert_eq!(item_row_summary(&items[0]), "d d");
}

#[test]
fn id_patterns() {
    assert!(is_panel_id("crew") && is_panel_id("a-1") && is_panel_id(&"a".repeat(40)));
    assert!(
        !is_panel_id("")
            && !is_panel_id("-a")
            && !is_panel_id("A")
            && !is_panel_id("a.b")
            && !is_panel_id(&"a".repeat(41))
    );
    assert!(is_item_id("run-1") && is_item_id("a.b_c") && is_item_id(&"a".repeat(64)));
    assert!(
        !is_item_id("Bad Id")
            && !is_item_id(".a")
            && !is_item_id(&"a".repeat(65))
            && !is_item_id("é")
    );
}
