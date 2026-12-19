//! What a rail panel and a tool result ask the app to draw:
//! `parseExtensionPanel` and `parseExtensionToolView` of
//! `lib/pi/extension-blocks.ts`.

use serde_json::Value;

use crate::blocks::{Block, is_item_id, is_panel_id, parse_blocks};
use crate::js::{as_record, as_string, clip, finite, js_round, js_trim};
use pc_protocol::extension::PanelPayload;

/// `ExtensionPanelAttention`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAttention {
    Warning,
    Error,
}

/// A live rail panel an extension declared with `pichamber.panel`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionPanel {
    /// `^[a-z0-9][a-z0-9-]{0,39}$`.
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub badge: Option<String>,
    /// 0..=999.
    pub count: Option<u32>,
    pub attention: Option<PanelAttention>,
    /// Empty when the panel draws HTML.
    pub blocks: Vec<Block>,
    /// The panel's own page, drawn in a sandboxed frame instead of blocks.
    pub html: Option<String>,
    /// Handed to the page (`pichamber.data`); updates without reloading it.
    /// `Some(Null)` is a deliberate JSON `null`.
    pub data: Option<Value>,
}

/// Longest panel title.
pub const MAX_PANEL_TITLE: usize = 40;
/// Longest panel badge.
pub const MAX_PANEL_BADGE: usize = 24;
/// Largest panel count shown.
pub const MAX_PANEL_COUNT: u32 = 999;

/// `parseExtensionPanel` on loose JSON (`{ id, title, icon?, badge?, count?,
/// attention?, body? }`): `None` when it has no valid id or title.
pub fn parse_panel_value(raw: &Value) -> Option<ExtensionPanel> {
    let record = as_record(raw)?;
    let id = as_string(record.get("id")).filter(|id| is_panel_id(id))?;
    let title = clip(as_string(record.get("title")), MAX_PANEL_TITLE)?;
    let body = record.get("body").and_then(as_record);
    let html = body
        .and_then(|b| as_string(b.get("html")))
        .filter(|h| !h.is_empty());
    Some(ExtensionPanel {
        id: id.to_owned(),
        title,
        icon: as_string(record.get("icon"))
            .filter(|i| !i.is_empty())
            .map(str::to_owned),
        badge: clip(as_string(record.get("badge")), MAX_PANEL_BADGE),
        count: finite(record.get("count"))
            .map(|n| js_round(n).clamp(0.0, f64::from(MAX_PANEL_COUNT)) as u32),
        attention: match as_string(record.get("attention")) {
            Some("warning") => Some(PanelAttention::Warning),
            Some("error") => Some(PanelAttention::Error),
            _ => None,
        },
        // An HTML body draws its page; blocks beside it are not read.
        blocks: if html.is_some() {
            Vec::new()
        } else {
            body.and_then(|b| b.get("blocks"))
                .map(parse_blocks)
                .unwrap_or_default()
        },
        html: html.map(str::to_owned),
        data: body.and_then(|b| b.get("data")).cloned(),
    })
}

/// `parseExtensionPanel` on a typed protocol panel (an `extension.panel`
/// event or a snapshot list entry).
///
/// The typed decode reads a JSON `body.data: null` as absent; use
/// [`parse_panel_value`] on the raw JSON when that distinction matters.
pub fn parse_panel(payload: &PanelPayload) -> Option<ExtensionPanel> {
    parse_panel_value(&serde_json::to_value(payload).ok()?)
}

// ------------------------------------------------------------ tool views

/// A tool view's JSON may be at most this many bytes.
pub const MAX_TOOL_VIEW_BYTES: usize = 64 * 1024;
/// A page view (`html`) gets more room: its HTML carries its own styles and script.
pub const MAX_TOOL_PAGE_BYTES: usize = 256 * 1024;
/// Longest tool-view title.
pub const MAX_TOOL_VIEW_TITLE: usize = 80;
/// Longest tool-view meta.
pub const MAX_TOOL_VIEW_META: usize = 40;

/// What a tool's result asks PiChamber to draw (`details.pichamber`).
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionToolView {
    pub title: Option<String>,
    pub meta: Option<String>,
    /// Empty when the view draws HTML.
    pub blocks: Vec<Block>,
    pub html: Option<String>,
    pub data: Option<Value>,
    /// "Open in panel" target.
    pub panel: Option<String>,
    pub item: Option<String>,
}

fn json_bytes(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// `parseExtensionToolView`: the tool view a call's result details ask for,
/// or `None`. Details are saved in the session file, so this shape is read
/// for as long as old sessions are:
///
/// ```text
/// details.pichamber = { view: { title?, meta?, blocks }, open?: { panel, item? } }
/// details.pichamber = { view: { title?, meta?, html, data? }, open?: ... }
/// ```
///
/// A `view` that is missing, empty, or over 64 KB (256 KB for a page) draws
/// nothing and the call's usual rendering stays; `open` without a `view`
/// draws nothing. The flat `pichamber.panel` field is not a link.
///
/// The React parse is cached per details object; callers here should cache
/// by tool part and revision, since a running call replaces its details on
/// every partial update.
pub fn parse_tool_view(details: &Value) -> Option<ExtensionToolView> {
    let details = as_record(details)?;
    let pichamber = details.get("pichamber").and_then(as_record)?;
    let view = pichamber.get("view").and_then(as_record)?;
    let raw_html = as_string(view.get("html"));
    let html = raw_html.filter(|h| !js_trim(h).is_empty());
    let limit = if html.is_some() {
        MAX_TOOL_PAGE_BYTES
    } else {
        MAX_TOOL_VIEW_BYTES
    };
    if json_bytes(&Value::Object(view.clone())) > limit {
        return None;
    }
    let blocks_array = view.get("blocks").is_some_and(Value::is_array);
    if html.is_none() && !blocks_array {
        return None;
    }
    let blocks = if html.is_some() {
        Vec::new()
    } else {
        view.get("blocks").map(parse_blocks).unwrap_or_default()
    };
    if html.is_none() && blocks.is_empty() {
        return None;
    }
    let open = pichamber.get("open").and_then(as_record);
    let panel = open
        .and_then(|o| as_string(o.get("panel")))
        .filter(|p| is_panel_id(p));
    let item = open.and_then(|o| as_string(o.get("item")));
    Some(ExtensionToolView {
        title: clip(as_string(view.get("title")), MAX_TOOL_VIEW_TITLE),
        meta: clip(as_string(view.get("meta")), MAX_TOOL_VIEW_META),
        blocks,
        html: html.map(str::to_owned),
        data: if html.is_some() {
            view.get("data").cloned()
        } else {
            None
        },
        panel: panel.map(str::to_owned),
        item: panel.and(item).filter(|i| is_item_id(i)).map(str::to_owned),
    })
}

/// `hasExtensionToolView`: whether a call's details carry a view that draws.
pub fn has_tool_view(details: &Value) -> bool {
    parse_tool_view(details).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{Block, find_item};
    use serde_json::json;

    #[test]
    fn panel_reads_its_fields_and_body_blocks() {
        let panel = parse_panel_value(&json!({
            "id": "crew", "title": "Crew", "icon": "robot-2", "badge": "2 working",
            "count": 1200, "attention": "warning",
            "body": { "blocks": [{ "component": "markdown", "props": { "body": "hi" } }] },
        }))
        .unwrap();
        assert_eq!(
            panel,
            ExtensionPanel {
                id: "crew".into(),
                title: "Crew".into(),
                icon: Some("robot-2".into()),
                badge: Some("2 working".into()),
                count: Some(999),
                attention: Some(PanelAttention::Warning),
                blocks: vec![Block::Markdown { body: "hi".into() }],
                html: None,
                data: None,
            }
        );
    }

    #[test]
    fn panel_defaults_and_page_bodies() {
        let bare =
            parse_panel_value(&json!({ "id": "crew", "title": "Crew", "attention": "loud" }))
                .unwrap();
        assert_eq!(
            (bare.attention, bare.blocks.len(), bare.html, bare.data),
            (None, 0, None, None)
        );
        let page = parse_panel_value(&json!({
            "id": "board", "title": "Board",
            "body": { "html": "<p>", "data": [1], "blocks": [{ "component": "markdown", "props": { "body": "x" } }] },
        }))
        .unwrap();
        assert_eq!(
            (page.html.as_deref(), page.data),
            (Some("<p>"), Some(json!([1])))
        );
        assert!(page.blocks.is_empty());
        assert_eq!(
            parse_panel_value(&json!({ "id": "-crew", "title": "Crew" })),
            None
        );
        assert_eq!(
            parse_panel_value(&json!({ "id": "crew", "title": "  " })),
            None
        );
        assert_eq!(parse_panel_value(&json!("crew")), None);
    }

    #[test]
    fn panel_count_rounds_and_clamps_and_title_clips() {
        let panel =
            parse_panel_value(&json!({ "id": "a", "title": "T".repeat(60), "count": -4.2 }))
                .unwrap();
        assert_eq!(panel.count, Some(0));
        assert_eq!(panel.title.chars().count(), 40);
        assert!(panel.title.ends_with('…'));
        assert_eq!(
            parse_panel_value(&json!({ "id": "a", "title": "T", "count": 2.5 }))
                .unwrap()
                .count,
            Some(3)
        );
        // An empty icon is no icon; a null data stays null on the raw path.
        let panel = parse_panel_value(
            &json!({ "id": "a", "title": "T", "icon": "", "body": { "data": null } }),
        )
        .unwrap();
        assert_eq!((panel.icon, panel.data), (None, Some(Value::Null)));
    }

    #[test]
    fn panel_from_the_typed_protocol_payload() {
        let payload: PanelPayload = serde_json::from_value(json!({
            "id": "crew", "title": "Crew", "count": 3, "attention": "error",
            "body": { "blocks": [{ "component": "code", "props": { "code": "ls" } }] },
        }))
        .unwrap();
        let panel = parse_panel(&payload).unwrap();
        assert_eq!(
            (panel.count, panel.attention),
            (Some(3), Some(PanelAttention::Error))
        );
        assert_eq!(panel.blocks.len(), 1);
    }

    #[test]
    fn tool_view_reads_details_pichamber_view_with_its_open_target() {
        let details = json!({
            "results": [],
            "pichamber": {
                "view": { "title": "Crew", "meta": "2 runs", "blocks": [{ "component": "items", "props": { "items": [{ "id": "run-1", "title": "scout" }] } }] },
                "open": { "panel": "crew", "item": "run-1" },
            },
        });
        assert!(has_tool_view(&details));
        let view = parse_tool_view(&details).unwrap();
        assert_eq!(view.title.as_deref(), Some("Crew"));
        assert_eq!(view.meta.as_deref(), Some("2 runs"));
        assert_eq!(
            (view.panel.as_deref(), view.item.as_deref()),
            (Some("crew"), Some("run-1"))
        );
        assert_eq!(
            find_item(&view.blocks, "run-1").map(|i| i.title.as_str()),
            Some("scout")
        );
    }

    #[test]
    fn tool_view_no_view_empty_view_or_bad_panel_id() {
        assert!(!has_tool_view(&json!({ "results": [] })));
        assert!(parse_tool_view(&json!({ "pichamber": { "view": { "blocks": [] } } })).is_none());
        let view = parse_tool_view(&json!({
            "pichamber": {
                "view": { "blocks": [{ "component": "markdown", "props": { "body": "x" } }] },
                "open": { "panel": "Not OK", "item": "run-1" },
            },
        }))
        .unwrap();
        assert_eq!((view.panel, view.item), (None, None));
    }

    #[test]
    fn tool_view_link_without_a_view_draws_nothing_and_flat_panel_is_not_a_link() {
        let markdown = json!([{ "component": "markdown", "props": { "body": "x" } }]);
        assert!(!has_tool_view(
            &json!({ "pichamber": { "open": { "panel": "crew" } } })
        ));
        let view = parse_tool_view(
            &json!({ "pichamber": { "view": { "blocks": markdown }, "panel": "crew" } }),
        )
        .unwrap();
        assert_eq!(view.panel, None);
    }

    #[test]
    fn tool_view_page_up_to_256kb_leaves_blocks_unread() {
        let details = json!({ "pichamber": {
            "view": { "title": "Board", "html": "<p>Hi</p>", "data": { "n": 1 }, "blocks": [{ "component": "markdown", "props": { "body": "x" } }] },
            "open": { "panel": "board" },
        } });
        let view = parse_tool_view(&details).unwrap();
        assert_eq!(
            view,
            ExtensionToolView {
                title: Some("Board".into()),
                meta: None,
                blocks: vec![],
                html: Some("<p>Hi</p>".into()),
                data: Some(json!({ "n": 1 })),
                panel: Some("board".into()),
                item: None,
            }
        );
        let page = |n: usize| json!({ "pichamber": { "view": { "html": format!("<p>{}</p>", "x".repeat(n)) } } });
        assert!(parse_tool_view(&page(100_000)).unwrap().html.is_some());
        assert!(parse_tool_view(&page(300_000)).is_none());
        assert!(parse_tool_view(&json!({ "pichamber": { "view": { "html": "   " } } })).is_none());
    }

    #[test]
    fn tool_view_over_64kb_is_ignored_so_the_call_keeps_its_rendering() {
        let big = json!({ "pichamber": { "view": { "blocks": [{ "component": "code", "props": { "code": "x".repeat(70_000) } }] } } });
        assert!(parse_tool_view(&big).is_none());
        assert!(!has_tool_view(&big));
    }
}
