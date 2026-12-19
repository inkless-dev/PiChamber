//! The declarative block model: `lib/pi/extension-blocks.ts` and the
//! component parsers of `lib/pi/extension-ui.ts`.
//!
//! A block is `{ component, props }` JSON from an extension (a card, a rail
//! panel body, a tool view). [`parse_blocks`] reads the loose JSON into plain
//! [`Block`] data the views draw. Like the React parser it never fails: what
//! cannot be drawn is dropped, and a component this build does not know
//! becomes [`Block::Unknown`], drawn as one "Needs a newer PiChamber" line so
//! the rest of the panel still shows. The daemon checks structure and size
//! before publishing; this side only enforces what it cannot draw.
//!
//! Limits (counted through sections and item details): 200 blocks, 4 levels
//! of nesting, 200 items per `items` block and 500 items per body.

use std::collections::HashSet;

use serde_json::Value;

use crate::actions::{Action, parse_actions};
use crate::js::{as_record, as_string, clip, finite, js_round, js_trim, truncate};
use crate::tones::Tone;

/// Most blocks one body may hold (`MAX_EXTENSION_BLOCKS`).
pub const MAX_EXTENSION_BLOCKS: usize = 200;
/// Deepest nesting: sections and item details count one level each.
pub const MAX_BLOCK_DEPTH: usize = 4;
/// Most items one `items` block reads.
pub const MAX_ITEMS_PER_BLOCK: usize = 200;
/// Most items one body draws, through sections and details.
pub const MAX_BODY_ITEMS: usize = 500;
/// Rows a `table` keeps.
pub const MAX_TABLE_ROWS: usize = 200;
/// Badges a `badges` block keeps.
pub const MAX_BADGES: usize = 24;
/// The latest steps a `steps` block keeps.
pub const MAX_STEPS: usize = 200;
/// Longest step text before it is cut with `…`.
pub const MAX_STEP_TEXT: usize = 2_000;
/// Longest component name kept on an unknown block.
pub const MAX_UNKNOWN_NAME: usize = 40;

/// One `kv` or `list` row.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub tone: Option<Tone>,
}

/// One badge.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub label: String,
    pub tone: Tone,
}

/// `ExtensionUiStep.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// A tool call, drawn in muted mono.
    Tool,
    /// Something the agent said.
    Text,
}

/// `ExtensionUiStep.state`: `failed` draws a red mark, `working` the working mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Failed,
    Working,
}

/// One step of a run, oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub kind: StepKind,
    pub text: String,
    pub state: Option<StepState>,
}

/// `ExtensionItemState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Done,
    Failed,
    Working,
    Waiting,
    Stopped,
}

impl ItemState {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "done" => Self::Done,
            "failed" => Self::Failed,
            "working" => Self::Working,
            "waiting" => Self::Waiting,
            "stopped" => Self::Stopped,
            _ => return None,
        })
    }

    /// `STATE_DEFAULTS`: the label and tone a state fills in.
    pub fn defaults(self) -> (&'static str, Tone) {
        match self {
            Self::Done => ("Done", Tone::Success),
            Self::Failed => ("Failed", Tone::Error),
            Self::Working => ("Working", Tone::Info),
            Self::Waiting => ("Waiting", Tone::Neutral),
            Self::Stopped => ("Stopped", Tone::Neutral),
        }
    }

    /// `STATE_ICON`: the icon a state draws. `None` for `Working`, which
    /// draws the working mark instead.
    pub fn icon(self) -> Option<&'static str> {
        match self {
            Self::Done => Some("check"),
            Self::Failed => Some("close-circle"),
            Self::Waiting => Some("time"),
            Self::Stopped => Some("forbid"),
            Self::Working => None,
        }
    }
}

/// An item's status chip.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemStatus {
    pub label: String,
    pub tone: Tone,
    pub state: Option<ItemState>,
}

/// An item's tile: an icon by name, or a model provider's logo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemIcon {
    Name(String),
    Provider(String),
}

/// One `items` row or card.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    /// `^[a-z0-9][a-z0-9._-]{0,63}$`, unique within its block.
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub meta: Option<String>,
    pub status: Option<ItemStatus>,
    pub icon: Option<ItemIcon>,
    /// Shown before the title, such as a step in a chain (0..=9999).
    pub number: Option<u32>,
    /// 0 to 1.
    pub progress: Option<f64>,
    /// One monospace line, such as the tool a run is on.
    pub step: Option<String>,
    /// What the row opens; `None` when it has no detail view.
    pub detail: Option<Vec<Block>>,
}

impl Item {
    /// Rows with a detail view are pressable by default (`hasDetail`).
    pub fn has_detail(&self) -> bool {
        self.detail.as_ref().is_some_and(|d| !d.is_empty())
    }
}

/// `items` layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemsLayout {
    List,
    Cards,
}

/// One drawable block.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Markdown {
        body: String,
    },
    Kv {
        rows: Vec<Row>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    /// `max` is always above zero (a bad max reads as 100).
    Progress {
        label: Option<String>,
        value: f64,
        max: f64,
    },
    Badges {
        items: Vec<Badge>,
    },
    List {
        items: Vec<Row>,
    },
    Code {
        language: Option<String>,
        code: String,
    },
    Steps {
        steps: Vec<Step>,
    },
    /// A heading over child blocks. It folds only when `collapsed` is set
    /// (`collapsed: true` in the JSON): the heading is then a toggle that
    /// starts folded. Without it the heading is plain.
    Section {
        title: String,
        count: Option<u64>,
        collapsed: bool,
        blocks: Vec<Block>,
    },
    Items {
        layout: ItemsLayout,
        items: Vec<Item>,
    },
    Actions {
        actions: Vec<Action>,
    },
    /// A component this build does not know: draw
    /// `Needs a newer PiChamber to show "<name>"`.
    Unknown {
        name: String,
    },
}

impl Block {
    /// The `component` name, for keys (`${index}:${component}`).
    pub fn component(&self) -> &str {
        match self {
            Self::Markdown { .. } => "markdown",
            Self::Kv { .. } => "kv",
            Self::Table { .. } => "table",
            Self::Progress { .. } => "progress",
            Self::Badges { .. } => "badges",
            Self::List { .. } => "list",
            Self::Code { .. } => "code",
            Self::Steps { .. } => "steps",
            Self::Section { .. } => "section",
            Self::Items { .. } => "items",
            Self::Actions { .. } => "actions",
            Self::Unknown { .. } => "unknown",
        }
    }

    /// The text of the unknown-block placeholder.
    pub fn unknown_text(name: &str) -> String {
        format!("Needs a newer PiChamber to show \"{name}\"")
    }
}

/// `ExtensionProgress`: the whole-number percent drawn and announced.
pub fn progress_percent(value: f64, max: f64) -> u32 {
    let max = if max > 0.0 { max } else { 100.0 };
    let clamped = value.max(0.0).min(max);
    js_round(clamped / max * 100.0) as u32
}

/// An item's accessible name: `title[, number][: status label]`.
pub fn item_label(item: &Item) -> String {
    let name = match item.number {
        Some(number) => format!("{}, {number}", item.title),
        None => item.title.clone(),
    };
    match &item.status {
        Some(status) => format!("{name}: {}", status.label),
        None => name,
    }
}

/// What mark leads an item's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusMark {
    /// The working mark, and the label shimmers.
    Working,
    /// A sprite icon.
    Icon(&'static str),
    /// A dot in the status tone (the status has no state).
    Dot,
}

/// `StatusMark`: which mark an item status draws.
pub fn status_mark(status: &ItemStatus) -> StatusMark {
    match status.state {
        Some(ItemState::Working) => StatusMark::Working,
        Some(state) => state.icon().map_or(StatusMark::Dot, StatusMark::Icon),
        None => StatusMark::Dot,
    }
}

/// `statusTone`: the theme text token for an item status. Work in progress
/// reads like the agent's own working line: muted, never a status colour.
pub fn status_text_token(status: &ItemStatus) -> &'static str {
    if status.state == Some(ItemState::Working) {
        "muted-foreground"
    } else {
        status.tone.text_token()
    }
}

/// `ItemRow`'s middle column: the description, else the step, else nothing.
pub fn item_row_summary(item: &Item) -> &str {
    item.description
        .as_deref()
        .or(item.step.as_deref())
        .unwrap_or("")
}

// ------------------------------------------------------------- id rules

fn id_matches(value: &str, max_len: usize, rest: impl Fn(u8) -> bool) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > max_len || !value.is_ascii() {
        return false;
    }
    let lower_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    lower_alnum(bytes[0]) && bytes[1..].iter().all(|b| rest(*b))
}

/// `EXTENSION_PANEL_ID_PATTERN`: `^[a-z0-9][a-z0-9-]{0,39}$`.
pub fn is_panel_id(value: &str) -> bool {
    id_matches(value, 40, |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
    })
}

/// `EXTENSION_ITEM_ID_PATTERN`: `^[a-z0-9][a-z0-9._-]{0,63}$`.
pub fn is_item_id(value: &str) -> bool {
    id_matches(value, 64, |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
    })
}

fn is_icon_name(value: &str) -> bool {
    id_matches(value, 48, |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
    })
}

fn is_provider_id(value: &str) -> bool {
    is_item_id(value)
}

// -------------------------------------------------------------- parsers

struct Budget {
    remaining: i64,
    items: i64,
}

/// `parseExtensionBlocks`: the blocks the app can draw from a body's
/// `blocks` array. Anything but an array reads as no blocks.
pub fn parse_blocks(raw: &Value) -> Vec<Block> {
    match raw.as_array() {
        Some(list) => parse_block_values(list),
        None => Vec::new(),
    }
}

/// [`parse_blocks`] on an already-split list (a panel's `body.blocks`).
pub fn parse_block_values(list: &[Value]) -> Vec<Block> {
    let mut budget = Budget {
        remaining: MAX_EXTENSION_BLOCKS as i64,
        items: MAX_BODY_ITEMS as i64,
    };
    parse_block_list(list, 1, &mut budget)
}

fn parse_block_list(raw: &[Value], depth: usize, budget: &mut Budget) -> Vec<Block> {
    if depth > MAX_BLOCK_DEPTH {
        return Vec::new();
    }
    let mut blocks = Vec::new();
    for entry in raw {
        if budget.remaining <= 0 {
            break;
        }
        if let Some(block) = parse_block(entry, depth, budget) {
            blocks.push(block);
        }
    }
    blocks
}

fn parse_block(raw: &Value, depth: usize, budget: &mut Budget) -> Option<Block> {
    let record = as_record(raw)?;
    let component = as_string(record.get("component")).filter(|c| !c.is_empty())?;
    if budget.remaining <= 0 {
        return None;
    }
    budget.remaining -= 1;
    let empty = serde_json::Map::new();
    let props = record.get("props").and_then(as_record).unwrap_or(&empty);
    match component {
        "section" => {
            let title = clip(as_string(props.get("title")), 80)?;
            let blocks = match props.get("blocks").and_then(Value::as_array) {
                Some(list) => parse_block_list(list, depth + 1, budget),
                None => Vec::new(),
            };
            let count = finite(props.get("count")).map(|n| js_round(n).max(0.0) as u64);
            Some(Block::Section {
                title,
                count,
                collapsed: props.get("collapsed") == Some(&Value::Bool(true)),
                blocks,
            })
        }
        "items" => {
            let list = props.get("items").and_then(Value::as_array)?;
            let mut seen = HashSet::new();
            let mut items = Vec::new();
            for item in list.iter().take(MAX_ITEMS_PER_BLOCK) {
                if budget.items <= 0 {
                    break;
                }
                if let Some(parsed) = parse_item(item, depth, budget, &mut seen) {
                    budget.items -= 1;
                    items.push(parsed);
                }
            }
            let layout = if as_string(props.get("layout")) == Some("cards") {
                ItemsLayout::Cards
            } else {
                ItemsLayout::List
            };
            Some(Block::Items { layout, items })
        }
        "actions" => parse_actions(props.get("actions").unwrap_or(&Value::Null))
            .map(|actions| Block::Actions { actions }),
        other => Some(
            parse_card_props(other, props).unwrap_or_else(|| Block::Unknown {
                name: truncate(other, MAX_UNKNOWN_NAME),
            }),
        ),
    }
}

fn parse_item(
    raw: &Value,
    depth: usize,
    budget: &mut Budget,
    seen: &mut HashSet<String>,
) -> Option<Item> {
    let record = as_record(raw)?;
    let id = as_string(record.get("id"))?;
    let title = clip(as_string(record.get("title")), 80);
    if !is_item_id(id) || seen.contains(id) {
        return None;
    }
    let title = title?;
    seen.insert(id.to_owned());
    let number = finite(record.get("number"))
        .filter(|n| n.fract() == 0.0 && (0.0..=9999.0).contains(n))
        .map(|n| n as u32);
    let detail = match record.get("detail").and_then(Value::as_array) {
        Some(list) => Some(parse_block_list(list, depth + 1, budget)).filter(|d| !d.is_empty()),
        None => None,
    };
    Some(Item {
        id: id.to_owned(),
        title,
        description: clip(as_string(record.get("description")), 200),
        meta: clip(as_string(record.get("meta")), 40),
        status: record.get("status").and_then(parse_item_status),
        icon: record.get("icon").and_then(parse_item_icon),
        number,
        progress: finite(record.get("progress")).map(|p| p.clamp(0.0, 1.0)),
        step: clip(as_string(record.get("step")), 120),
        detail,
    })
}

/// A label, a `state`, or both; a state fills in the label and tone not given.
fn parse_item_status(raw: &Value) -> Option<ItemStatus> {
    let status = as_record(raw)?;
    let label = clip(as_string(status.get("label")), 24);
    let state = as_string(status.get("state")).and_then(ItemState::parse);
    if label.is_none() && state.is_none() {
        return None;
    }
    let fallback = state.map(ItemState::defaults);
    let tone = match (status.get("tone"), fallback) {
        (None, Some((_, tone))) => tone,
        (tone, _) => Tone::parse(tone),
    };
    Some(ItemStatus {
        label: label
            .or_else(|| fallback.map(|(l, _)| l.to_owned()))
            .unwrap_or_default(),
        tone,
        state,
    })
}

fn parse_item_icon(raw: &Value) -> Option<ItemIcon> {
    if let Some(name) = raw.as_str() {
        return is_icon_name(name).then(|| ItemIcon::Name(name.to_owned()));
    }
    let provider = as_string(as_record(raw)?.get("provider"))?;
    is_provider_id(provider).then(|| ItemIcon::Provider(provider.to_owned()))
}

// ------------------------------------------------------- card components

fn parse_rows(value: Option<&Value>) -> Option<Vec<Row>> {
    let list = value?.as_array()?;
    let mut rows = Vec::new();
    for raw in list {
        let Some(record) = as_record(raw) else {
            continue;
        };
        let Some(label) = as_string(record.get("label")) else {
            continue;
        };
        rows.push(Row {
            label: label.to_owned(),
            value: as_string(record.get("value")).unwrap_or("").to_owned(),
            tone: record.get("tone").map(|tone| Tone::parse(Some(tone))),
        });
    }
    Some(rows)
}

/// `parseProps`: one card component (`markdown`, `kv`, `list`, `table`,
/// `progress`, `badges`, `steps`, `code`). `None` when the component is not
/// one of those or its props do not draw anything.
pub fn parse_card_props(component: &str, props: &serde_json::Map<String, Value>) -> Option<Block> {
    match component {
        "markdown" => {
            let body = as_string(props.get("body")).or_else(|| as_string(props.get("text")))?;
            Some(Block::Markdown {
                body: body.to_owned(),
            })
        }
        "kv" => parse_rows(props.get("rows"))
            .filter(|rows| !rows.is_empty())
            .map(|rows| Block::Kv { rows }),
        "list" => {
            // `props.items ?? props.rows`
            let source = props
                .get("items")
                .filter(|v| !v.is_null())
                .or_else(|| props.get("rows"));
            parse_rows(source)
                .filter(|rows| !rows.is_empty())
                .map(|items| Block::List { items })
        }
        "table" => {
            let columns_raw = props.get("columns")?.as_array()?;
            let rows_raw = props.get("rows")?.as_array()?;
            let columns: Vec<String> = columns_raw
                .iter()
                .map(|c| c.as_str().unwrap_or("").to_owned())
                .filter(|c| !c.is_empty())
                .collect();
            if columns.is_empty() {
                return None;
            }
            let mut rows = Vec::new();
            for raw in rows_raw.iter().take(MAX_TABLE_ROWS) {
                let Some(cells) = raw.as_array() else {
                    continue;
                };
                rows.push(
                    cells
                        .iter()
                        .map(|c| c.as_str().unwrap_or("").to_owned())
                        .take(columns.len())
                        .collect(),
                );
            }
            (!rows.is_empty()).then_some(Block::Table { columns, rows })
        }
        "progress" => {
            let value = finite(props.get("value"))?;
            let max = finite(props.get("max")).unwrap_or(100.0);
            Some(Block::Progress {
                label: as_string(props.get("label")).map(str::to_owned),
                value,
                max: if max > 0.0 { max } else { 100.0 },
            })
        }
        "badges" => {
            let list = props.get("items")?.as_array()?;
            let items: Vec<Badge> = list
                .iter()
                .filter_map(|raw| {
                    if let Some(record) = as_record(raw) {
                        let label = as_string(record.get("label")).filter(|l| !l.is_empty())?;
                        return Some(Badge {
                            label: label.to_owned(),
                            tone: Tone::parse(record.get("tone")),
                        });
                    }
                    let label = raw.as_str().filter(|l| !l.is_empty())?;
                    Some(Badge {
                        label: label.to_owned(),
                        tone: Tone::Neutral,
                    })
                })
                .take(MAX_BADGES)
                .collect();
            (!items.is_empty()).then_some(Block::Badges { items })
        }
        "steps" => {
            let list = props.get("steps")?.as_array()?;
            // The latest steps matter most: a long run keeps its last 200.
            let skip = list.len().saturating_sub(MAX_STEPS);
            let mut steps = Vec::new();
            for raw in &list[skip..] {
                let record = as_record(raw);
                let text = record
                    .and_then(|r| as_string(r.get("text")))
                    .or_else(|| raw.as_str());
                let Some(text) = text.filter(|t| !js_trim(t).is_empty()) else {
                    continue;
                };
                let state = match record.and_then(|r| as_string(r.get("state"))) {
                    Some("failed") => Some(StepState::Failed),
                    Some("working") => Some(StepState::Working),
                    _ => None,
                };
                let kind = if record.and_then(|r| as_string(r.get("kind"))) == Some("tool") {
                    StepKind::Tool
                } else {
                    StepKind::Text
                };
                let text = if crate::js::utf16_len(text) > MAX_STEP_TEXT {
                    format!("{}…", crate::js::slice_utf16(text, MAX_STEP_TEXT))
                } else {
                    text.to_owned()
                };
                steps.push(Step { kind, text, state });
            }
            (!steps.is_empty()).then_some(Block::Steps { steps })
        }
        "code" => {
            let code = as_string(props.get("code"))?;
            Some(Block::Code {
                language: as_string(props.get("language")).map(str::to_owned),
                code: code.to_owned(),
            })
        }
        _ => None,
    }
}

/// `findExtensionItem`: an item by id anywhere in a block tree (sections
/// included), for list-then-detail.
pub fn find_item<'a>(blocks: &'a [Block], item_id: &str) -> Option<&'a Item> {
    for block in blocks {
        match block {
            Block::Items { items, .. } => {
                if let Some(found) = items.iter().find(|i| i.id == item_id) {
                    return Some(found);
                }
            }
            Block::Section { blocks, .. } => {
                if let Some(found) = find_item(blocks, item_id) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[path = "blocks_tests.rs"]
mod tests;
