//! `parseExtensionChatItem` of `lib/pi/extension-ui.ts`: what an
//! extension-authored chat item (`extension.entry` / `extension.message`
//! with a `pichamber.*` custom type) renders as.
//!
//! A card is a descriptor saved by `pichamber.card(ctx, card)`: either a
//! single card component, or a list of blocks, plus actions. Anything that
//! does not parse falls back to a title and a body of the raw text and data.
//!
//! Not ported: `sanitizeExtensionMessageRender`, `tidyMessageRender` and
//! `renderRestatesText` (the ANSI message-render path), which belong with the
//! ANSI text model in the timeline.

use serde_json::Value;

use crate::actions::{Action, parse_actions};
use crate::blocks::{Block, parse_card_props};
use crate::js::{as_record, as_string, js_trim, truncate};

/// What `pichamber.card()` saves.
pub const CARD_TYPE: &str = "pichamber.card";
/// Every custom type with this prefix reads as a card (`pichamber.ui`, 1.0.6, included).
pub const UI_NAMESPACE: &str = "pichamber.";
/// Versioned protocol marker for the declarative UI surface.
pub const UI_PROTOCOL: &str = "pichamber-extension-ui";
pub const UI_VERSION: f64 = 1.0;

const MAX_ID: usize = 128;
const MAX_TITLE: usize = 256;
const MAX_FALLBACK_BODY: usize = 5_000;
const MAX_FALLBACK_JSON: usize = 2_000;

/// What a card draws as its main content.
#[derive(Debug, Clone, PartialEq)]
pub enum CardContent {
    /// One card component (a [`Block`] other than section, items, actions or
    /// unknown). An empty markdown body draws nothing, but the actions still do.
    Component(Block),
    /// A card made of raw `blocks`, to parse with
    /// [`crate::parse_blocks`] (they share the panel vocabulary).
    Blocks(Vec<Value>),
}

/// `ExtensionUiDescriptor`.
#[derive(Debug, Clone, PartialEq)]
pub struct CardDescriptor {
    /// Stable identity; later entries with the same id may replace this card.
    pub id: Option<String>,
    pub title: Option<String>,
    pub content: CardContent,
    pub actions: Option<Vec<Action>>,
}

/// `ParsedExtensionItem`.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedExtensionItem {
    Ui(CardDescriptor),
    Fallback { title: String, body: String },
}

/// The inputs of one extension chat item.
#[derive(Debug, Clone, Default)]
pub struct ChatItemInput<'a> {
    pub custom_type: Option<&'a str>,
    pub data: Option<&'a Value>,
    pub details: Option<&'a Value>,
    pub text: Option<&'a str>,
}

fn empty_markdown() -> CardContent {
    CardContent::Component(Block::Markdown {
        body: String::new(),
    })
}

fn identity(source: &serde_json::Map<String, Value>) -> (Option<String>, Option<String>) {
    (
        as_string(source.get("id")).map(|id| truncate(id, MAX_ID)),
        as_string(source.get("title")).map(|t| truncate(t, MAX_TITLE)),
    )
}

fn pretty_json(value: &Value, limit: usize) -> String {
    let text =
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "[unserializable data]".into());
    if crate::js::utf16_len(&text) > limit {
        format!("{}…", crate::js::slice_utf16(&text, limit))
    } else {
        text
    }
}

/// `parseExtensionChatItem`.
pub fn parse_extension_chat_item(input: &ChatItemInput<'_>) -> ParsedExtensionItem {
    let namespaced = input
        .custom_type
        .is_some_and(|t| t.starts_with(UI_NAMESPACE));
    let source = if namespaced {
        input
            .data
            .and_then(as_record)
            .and_then(|d| d.get("ui"))
            .and_then(as_record)
            .or_else(|| input.data.and_then(as_record))
            .or_else(|| input.details.and_then(as_record))
    } else {
        None
    };

    if let Some(source) = source
        && let Some(descriptor) = descriptor_from(source)
    {
        return ParsedExtensionItem::Ui(descriptor);
    }

    let mut parts: Vec<String> = Vec::new();
    if let Some(text) = input.text.map(js_trim).filter(|t| !t.is_empty()) {
        parts.push(text.to_owned());
    }
    if let Some(data) = input.data {
        parts.push(pretty_json(data, MAX_FALLBACK_JSON));
    } else if let Some(details) = input.details {
        parts.push(pretty_json(details, MAX_FALLBACK_JSON));
    }
    ParsedExtensionItem::Fallback {
        title: input.custom_type.unwrap_or("Extension").to_owned(),
        body: parts.join("\n\n"),
    }
}

fn descriptor_from(source: &serde_json::Map<String, Value>) -> Option<CardDescriptor> {
    // Version gate: unknown major versions degrade to the fallback so a
    // future breaking schema does not crash older clients.
    if as_string(source.get("protocol")).is_some_and(|p| !p.is_empty() && p != UI_PROTOCOL) {
        return None;
    }
    if source
        .get("version")
        .and_then(Value::as_f64)
        .is_some_and(|v| v != UI_VERSION)
    {
        return None;
    }
    let (id, title) = identity(source);
    let actions = parse_actions(source.get("actions").unwrap_or(&Value::Null));

    if let Some(blocks) = source
        .get("blocks")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
    {
        return Some(CardDescriptor {
            id,
            title,
            content: CardContent::Blocks(blocks.clone()),
            actions,
        });
    }
    let component = as_string(source.get("component"))
        .or_else(|| as_string(source.get("type")))
        .filter(|c| !c.is_empty());
    if let Some(component) = component {
        let empty = serde_json::Map::new();
        let props = source.get("props").and_then(as_record).unwrap_or(&empty);
        let parsed = parse_card_props(component, props);
        if parsed.is_some() || actions.is_some() {
            // Unrecognized component names still render their actions
            // through a generic card body instead of being dropped.
            return Some(CardDescriptor {
                id,
                title,
                content: parsed.map_or_else(empty_markdown, CardContent::Component),
                actions,
            });
        }
    }
    // A namespaced item with no renderable component: a title-bearing
    // payload with text or body still reads as a markdown card.
    if as_string(source.get("title")).is_some_and(|t| !t.is_empty())
        || as_string(source.get("text")).is_some_and(|t| !t.is_empty())
        || as_string(source.get("body")).is_some_and(|t| !t.is_empty())
    {
        let body = as_string(source.get("text"))
            .or_else(|| as_string(source.get("body")))
            .unwrap_or("");
        if !body.is_empty() {
            return Some(CardDescriptor {
                id,
                title,
                content: CardContent::Component(Block::Markdown {
                    body: truncate(body, MAX_FALLBACK_BODY),
                }),
                actions,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(custom_type: &str, data: Value) -> ParsedExtensionItem {
        parse_extension_chat_item(&ChatItemInput {
            custom_type: Some(custom_type),
            data: Some(&data),
            ..ChatItemInput::default()
        })
    }

    #[test]
    fn a_card_component_with_actions() {
        let item = parse(
            "pichamber.card",
            json!({
                "id": "explore", "title": "Explore progress", "component": "progress",
                "props": { "label": "Files indexed", "value": 40, "max": 100 },
                "actions": [{ "label": "Focus repo", "command": "explore:focus", "args": "src" }],
            }),
        );
        let ParsedExtensionItem::Ui(card) = item else {
            panic!("expected a card")
        };
        assert_eq!(card.id.as_deref(), Some("explore"));
        assert_eq!(card.title.as_deref(), Some("Explore progress"));
        assert_eq!(
            card.content,
            CardContent::Component(Block::Progress {
                label: Some("Files indexed".into()),
                value: 40.0,
                max: 100.0
            })
        );
        assert_eq!(card.actions.unwrap().len(), 1);
    }

    #[test]
    fn the_1_0_6_ui_wrapper_and_blocks_cards() {
        let item = parse(
            "pichamber.ui",
            json!({ "ui": { "title": "T", "blocks": [{ "component": "markdown", "props": { "body": "x" } }] } }),
        );
        let ParsedExtensionItem::Ui(card) = item else {
            panic!()
        };
        assert!(matches!(card.content, CardContent::Blocks(ref b) if b.len() == 1));
    }

    #[test]
    fn unknown_components_keep_their_actions_and_drop_without_them() {
        let with = parse(
            "pichamber.card",
            json!({ "component": "chart", "actions": [{ "label": "Go", "command": "go" }] }),
        );
        let ParsedExtensionItem::Ui(card) = with else {
            panic!()
        };
        assert_eq!(card.content, empty_markdown());
        assert!(card.actions.is_some());
        let without = parse("pichamber.card", json!({ "component": "chart" }));
        assert!(matches!(without, ParsedExtensionItem::Fallback { .. }));
    }

    #[test]
    fn version_and_protocol_gate_to_the_fallback() {
        for data in [
            json!({ "version": 2, "component": "markdown", "props": { "body": "x" } }),
            json!({ "protocol": "other", "component": "markdown", "props": { "body": "x" } }),
        ] {
            assert!(matches!(
                parse("pichamber.card", data),
                ParsedExtensionItem::Fallback { .. }
            ));
        }
        let ok = parse(
            "pichamber.card",
            json!({ "protocol": UI_PROTOCOL, "version": 1, "component": "markdown", "props": { "body": "x" } }),
        );
        assert!(matches!(ok, ParsedExtensionItem::Ui(_)));
    }

    #[test]
    fn text_bodies_read_as_markdown_cards() {
        let item = parse(
            "pichamber.note",
            json!({ "title": "Heads up", "text": "Body here" }),
        );
        let ParsedExtensionItem::Ui(card) = item else {
            panic!()
        };
        assert_eq!(
            card.content,
            CardContent::Component(Block::Markdown {
                body: "Body here".into()
            })
        );
        // A title alone has nothing to draw: fallback.
        assert!(matches!(
            parse("pichamber.note", json!({ "title": "Only a title" })),
            ParsedExtensionItem::Fallback { .. }
        ));
    }

    #[test]
    fn other_custom_types_fall_back_with_text_and_data() {
        let data = json!({ "a": 1 });
        let item = parse_extension_chat_item(&ChatItemInput {
            custom_type: Some("acme.thing"),
            data: Some(&data),
            text: Some("  hello  "),
            ..ChatItemInput::default()
        });
        assert_eq!(
            item,
            ParsedExtensionItem::Fallback {
                title: "acme.thing".into(),
                body: "hello\n\n{\n  \"a\": 1\n}".into(),
            }
        );
        let details = json!([1]);
        let item = parse_extension_chat_item(&ChatItemInput {
            details: Some(&details),
            ..ChatItemInput::default()
        });
        assert_eq!(
            item,
            ParsedExtensionItem::Fallback {
                title: "Extension".into(),
                body: "[\n  1\n]".into()
            }
        );
    }
}
