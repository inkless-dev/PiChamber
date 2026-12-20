//! The chat transcript, drawn from `pc-timeline` rows: user bubbles, the turn header
//! ("Worked for 2.7s · 1 file read ›"), the activity rail (progress text, thinking, tools),
//! assistant Markdown with error banners, and the message footer.
//!
//! Geometry follows the React layout dumps of the fixtures (`/root/pcdemo/layout/*-dark.json`):
//! `.chat-message-column` is max 960 px, centred, `px-6`, 16 px under the header.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use std::collections::HashMap;
use std::rc::Rc;

use std::sync::Arc;

use pc_markdown::{Block, IncrementalParse};

use gpui_kit::{FollowMode, ListAlignment, ListState};
use pc_sync::Transcript;
use pc_sync::model::Ms;
use pc_timeline::rows::{AssistantRow, Footer};
use pc_timeline::tool_format::format_tool_duration;
use pc_timeline::{
    BannerTone, BodyKind, BodyPart, HeaderStatus, ProjectOptions, RailItem, RailToggle, Row,
    RowKind, TimelineCache, ToolDescription, ToolView, ViewStates, resolve_part,
};
use pc_ui::{Icon, IconButton, RichRun, RichText, Tip, Typo, TypoExt, Ui};

use crate::md_view::{self, MdCtx};
use crate::reveal::{Input as RevealInput, Reveal, Schedule};
use crate::shell::Shell;

/// `max-w-[960px]` of `.chat-message-column`.
const COLUMN_MAX: f32 = 960.0;
/// Body text: `leading-relaxed` at 14 px.
const BODY_LH: f32 = 23.0;
/// Activity-rail prose: `leading-normal`.
const RAIL_LH: f32 = 21.0;

/// Provider logos by provider id.
pub type Logos = std::collections::HashMap<String, std::sync::Arc<gpui_kit::Image>>;

/// Providers named in footers (their logos are needed this frame).
pub fn providers(rows: &[Row]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        if let RowKind::Assistant(a) = &row.kind
            && let Some(model) = a.footer.as_ref().and_then(|f| f.facts.model.as_ref())
            && !out.contains(&model.provider_id)
        {
            out.push(model.provider_id.clone());
        }
    }
    out
}

/// One session's projection plus its per-turn view state (rail disclosure), and the virtual
/// list that draws it: only rows in (and near) the viewport are built each frame.
/// `BashExecutionRow`'s output box keeps its newest lines in view, like a terminal, until the
/// user scrolls up inside it; scrolling back to the end resumes that. One scroll handle per
/// row, with the output length it last saw.
#[derive(Default)]
pub struct BashScroll(std::cell::RefCell<HashMap<String, (gpui_kit::ScrollHandle, usize)>>);

/// `OUTPUT_END_TOLERANCE_PX`.
const OUTPUT_END_TOLERANCE: f32 = 8.0;

impl BashScroll {
    /// The row's handle; new output follows to the end when the box was at its end.
    fn handle(&self, key: &str, output_len: usize) -> gpui_kit::ScrollHandle {
        let mut map = self.0.borrow_mut();
        let (handle, seen) = map.entry(key.to_string()).or_insert_with(|| {
            // A new box opens at its end (the layout effect runs on mount too).
            let handle = gpui_kit::ScrollHandle::new();
            handle.scroll_to_bottom();
            (handle, output_len)
        });
        if *seen != output_len {
            let top = -f32::from(handle.offset().y);
            let max = f32::from(handle.max_offset().y);
            if max - top <= OUTPUT_END_TOLERANCE {
                handle.scroll_to_bottom();
            }
            *seen = output_len;
        }
        handle.clone()
    }

    fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

pub struct TimelineState {
    cache: TimelineCache,
    pub bash_scroll: BashScroll,
    pub views: ViewStates,
    session: Option<String>,
    version: Option<u64>,
    /// Open every rail (`--expand`, for parity captures).
    pub expand_all: bool,
    /// The virtual list over `items`.
    pub list: ListState,
    /// The list as the overlay scrollbar sees it (`userIntentOnly`).
    pub scroll: pc_ui::scrollbar::UserIntent,
    /// The drawn rows (closed rails and ungrouped rows dropped), shared with the item renderer.
    shown: Rc<Vec<Row>>,
    /// List items: top spacer, rows (assistant text split into Markdown blocks), bottom spacer.
    items: Rc<Vec<Item>>,
    /// Incrementally parsed Markdown by body-part key (streaming re-parses only the tail), and
    /// the block list last handed to items.
    parsed: HashMap<String, (IncrementalParse, Blocks)>,
    /// (session, transcript version, disclosure generation, reveal generation) `items` were
    /// built for.
    shown_for: Option<(String, u64, u64, u64)>,
    /// The latest projection and what it was built for; `shown` lags it until items rebuild.
    projected: Rc<Vec<Row>>,
    projected_for: Option<(String, u64, u64)>,
    /// Some row is still streaming.
    streaming: bool,
    /// Paced reveal and word fade of streaming text.
    pub reveal: Reveal,
    /// Bumped whenever a disclosure changes.
    generation: u64,
    /// Bumped when list item indices shift or the session changes; text selection keys on
    /// item indices, so the app drops the selection when this moves.
    pub keys_epoch: u64,
    /// Measure every row on (re)load so pixel offsets are exact (`--scroll` captures).
    pub measure_all: bool,
    /// Extension notices showing all their lines (Show more).
    pub notices_open: std::collections::HashSet<String>,
    /// Rail rows and footers entering in a live turn.
    pub arrivals: crate::arrivals::Arrivals,
}

/// A text part's top-level blocks, shared by its list items.
pub type Blocks = Rc<Vec<Arc<Block>>>;

/// Rows built beyond the viewport edges, so scrolling never shows unbuilt space.
const OVERDRAW: f32 = 800.0;

/// One virtual-list item. A long assistant message is many items (one per Markdown block), so
/// a frame builds and lays out only the blocks near the viewport.
#[derive(Clone, Debug)]
pub enum Item {
    Top,
    Bottom,
    /// A whole row by index into the shown rows.
    Row(usize),
    /// One block of an assistant row's text part.
    Block(BlockItem),
    /// An assistant row's error banner and footer.
    End(usize),
}

#[derive(Clone, Debug)]
pub struct BlockItem {
    pub row: usize,
    /// The body part's key (its reveal ink).
    pub part: Rc<str>,
    /// The text part's blocks; `index` is this item's block (`None`: an empty part).
    pub blocks: Blocks,
    pub index: Option<usize>,
    /// The row's first text part (later parts sit 8 px below the previous one).
    pub first_part: bool,
    /// Settled text is highlighted; streaming text is not.
    pub settled: bool,
}

impl BlockItem {
    fn first(&self) -> bool {
        self.index.is_none_or(|i| i == 0)
    }

    fn last(&self) -> bool {
        self.index.is_none_or(|i| i + 1 == self.blocks.len())
    }

    fn block(&self) -> Option<&Block> {
        self.index.and_then(|i| self.blocks.get(i)).map(|b| &**b)
    }

    fn prev_bottom(&self) -> Option<f32> {
        let i = self.index?.checked_sub(1)?;
        self.blocks.get(i).map(|b| md_view::bottom_margin(b))
    }
}

/// Whether two items draw the same thing (so the list keeps the old one's measured height).
fn same_item(a: &Item, old_rows: &[Row], b: &Item, new_rows: &[Row]) -> bool {
    match (a, b) {
        (Item::Top, Item::Top) | (Item::Bottom, Item::Bottom) => true,
        (Item::Row(x), Item::Row(y)) => match (old_rows.get(*x), new_rows.get(*y)) {
            // The gate shows no count, only whether "Load all history" is offered: an older page
            // folding in more turns leaves it (and the scroll position) alone.
            (
                Some(Row {
                    kind: RowKind::HistoryGate { turn_ids: a },
                    ..
                }),
                Some(Row {
                    kind: RowKind::HistoryGate { turn_ids: b },
                    ..
                }),
            ) => {
                let batch = pc_timeline::disclosure::HISTORY_FOLD_REVEAL_BATCH;
                (a.len() > batch) == (b.len() > batch)
            }
            (a, b) => a == b,
        },
        (Item::End(x), Item::End(y)) => match (old_rows.get(*x), new_rows.get(*y)) {
            (Some(r), Some(s)) => match (&r.kind, &s.kind) {
                (RowKind::Assistant(p), RowKind::Assistant(q)) => {
                    r.key == s.key
                        && p.error == q.error
                        && p.footer == q.footer
                        && p.working == q.working
                }
                _ => false,
            },
            _ => false,
        },
        (Item::Block(x), Item::Block(y)) => {
            old_rows.get(x.row).map(|r| &r.key) == new_rows.get(y.row).map(|r| &r.key)
                && x.index == y.index
                && x.first_part == y.first_part
                && x.settled == y.settled
                && x.last() == y.last()
                && (Rc::ptr_eq(&x.blocks, &y.blocks) || {
                    // Kept blocks are the same `Arc`s; compare contents only otherwise.
                    let same =
                        |b: &BlockItem, i: Option<usize>| i.and_then(|i| b.blocks.get(i)).cloned();
                    let prev = |i: Option<usize>| i.and_then(|i| i.checked_sub(1));
                    let eq = |a: Option<Arc<Block>>, b: Option<Arc<Block>>| match (a, b) {
                        (Some(a), Some(b)) => Arc::ptr_eq(&a, &b) || a == b,
                        (None, None) => true,
                        _ => false,
                    };
                    eq(same(x, x.index), same(y, y.index))
                        && eq(same(x, prev(x.index)), same(y, prev(y.index)))
                })
        }
        _ => false,
    }
}

/// The changed middle between two item lists: `(prefix, old_end, new_end)`.
fn changed_items(
    old: &[Item],
    old_rows: &[Row],
    new: &[Item],
    new_rows: &[Row],
) -> (usize, usize, usize) {
    let same = |a: &Item, b: &Item| same_item(a, old_rows, b, new_rows);
    let prefix = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| same(a, b))
        .count();
    (prefix, old.len() - suffix, new.len() - suffix)
}

impl Default for TimelineState {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW));
        Self {
            cache: TimelineCache::default(),
            bash_scroll: BashScroll::default(),
            views: ViewStates::default(),
            session: None,
            version: None,
            expand_all: false,
            list: list.clone(),
            scroll: pc_ui::scrollbar::UserIntent::new(list),
            shown: Rc::default(),
            items: Rc::default(),
            parsed: HashMap::new(),
            shown_for: None,
            projected: Rc::default(),
            projected_for: None,
            streaming: false,
            reveal: Reveal::default(),
            generation: 0,
            keys_epoch: 0,
            measure_all: false,
            notices_open: Default::default(),
            arrivals: Default::default(),
        }
    }
}

/// The text parts the reveal steps this frame: those of streaming rows (the last part is live,
/// earlier ones were superseded) and any part still pacing or fading after its row settled.
fn reveal_inputs<'a>(rows: &'a [Row], t: &'a Transcript, reveal: &Reveal) -> Vec<RevealInput<'a>> {
    let mut out = Vec::new();
    for row in rows {
        let RowKind::Assistant(a) = &row.kind else {
            continue;
        };
        let streaming = a.liveness == pc_timeline::Liveness::Streaming;
        let texts: Vec<&BodyPart> = a
            .parts
            .iter()
            .filter(|p| matches!(p.kind, BodyKind::Text { .. }))
            .collect();
        for (i, part) in texts.iter().enumerate() {
            let last = i + 1 == texts.len();
            if !streaming && !reveal.tracks(&part.key) {
                continue;
            }
            out.push(RevealInput {
                key: &part.key,
                text: part_text(t, part),
                live: streaming && last,
                superseded: streaming && !last,
            });
        }
    }
    out
}

/// Whether a row draws anything.
fn drawn(row: &Row) -> bool {
    !matches!(
        row.kind,
        RowKind::Rail { open: false, .. }
            | RowKind::Ungrouped(
                pc_timeline::Ungrouped::Extension { .. } | pc_timeline::Ungrouped::Other { .. }
            )
    )
}

impl TimelineState {
    /// Rows for `t`, re-projecting only when the transcript changed.
    pub fn rows(&mut self, t: &Transcript) -> Vec<Row> {
        if self.session.as_deref() != Some(t.session_id()) {
            self.cache.clear();
            self.views = ViewStates::default();
            self.bash_scroll.clear();
            self.session = Some(t.session_id().to_string());
            self.version = None;
        }
        if self.version != Some(t.version()) {
            let timeline = self.cache.update(
                t,
                &ProjectOptions::default(),
                pc_timeline::timeline::Dirty::All,
            );
            self.views.observe(timeline);
            if self.expand_all {
                for view in self.views.turns.values_mut() {
                    if !view.disclosure.is_expanded() {
                        view.disclosure.toggle();
                        self.generation += 1;
                    }
                }
            }
            self.version = Some(t.version());
        }
        match self.cache.timeline() {
            Some(timeline) => timeline.rows(&self.views),
            None => Vec::new(),
        }
    }

    /// `loadOlderHistory` / `loadAllHistory`: unfold the next two folded turns, or all of them.
    pub fn reveal_older(&mut self, folded: usize, all: bool) {
        let views = &mut self.views;
        views.revealed_older_turns = if all {
            views.revealed_older_turns + folded
        } else {
            pc_timeline::disclosure::next_revealed_older_count(views.revealed_older_turns, folded)
        };
        self.generation += 1;
    }

    /// "Load earlier activity": 40 more of a turn's tools.
    pub fn reveal_tools(&mut self, turn_id: &str) {
        if let Some(view) = self.views.turns.get_mut(turn_id) {
            view.visible_tools += pc_timeline::disclosure::ACTIVITY_LOAD_BATCH_SIZE;
            self.generation += 1;
        }
    }

    /// `loadEarlier` / `loadAll` of a turn's deferred assistant messages.
    pub fn reveal_assistants(&mut self, turn_id: &str, all: bool) {
        if let Some(view) = self.views.turns.get_mut(turn_id) {
            view.revealed_assistants = if all {
                usize::MAX / 2
            } else {
                view.revealed_assistants + pc_timeline::disclosure::ASSISTANT_MESSAGE_REVEAL_BATCH
            };
            self.generation += 1;
        }
    }

    pub fn toggle(&mut self, turn_id: &str) {
        if let Some(view) = self.views.turns.get_mut(turn_id) {
            view.disclosure.toggle();
            self.generation += 1;
        }
    }

    /// Bring the list up to date with `t`: a new session reloads it (at the bottom, following
    /// the tail, as the web UI enters a session); a change splices only the rows that differ,
    /// so measured heights elsewhere and the scroll anchor survive.
    ///
    /// Also steps the streaming reveal; the returned schedule says when to draw again.
    /// `instant`: reveal everything (the user is away from the tail).
    pub fn sync(&mut self, t: &Transcript, instant: bool) -> Schedule {
        let base = (t.session_id().to_string(), t.version(), self.generation);
        if self.projected_for.as_ref() != Some(&base) {
            let rows: Vec<Row> = self.rows(t).into_iter().filter(drawn).collect();
            self.arrivals.observe(t.session_id(), &rows);
            self.streaming = rows.iter().any(|r| {
                matches!(&r.kind, RowKind::Assistant(a) if a.liveness == pc_timeline::Liveness::Streaming)
            });
            self.projected = Rc::new(rows);
            // `rows` may have reset the views (new session); key on the generation after it.
            self.projected_for = Some((base.0.clone(), base.1, self.generation));
        }
        let schedule = if self.streaming || self.reveal.active() {
            let rows = Rc::clone(&self.projected);
            self.reveal
                .step(reveal_inputs(&rows, t, &self.reveal), instant)
        } else {
            Schedule::default()
        };
        let stamp = (
            base.0,
            base.1,
            self.projected_for.as_ref().map_or(0, |p| p.2),
            self.reveal.generation,
        );
        if self.shown_for.as_ref() == Some(&stamp) {
            return schedule;
        }
        let same_session = self.shown_for.as_ref().map(|s| s.0.as_str()) == Some(t.session_id());
        let rows = (*self.projected).clone();
        let items = self.items_for(&rows, t);
        if same_session {
            let (start, old_end, new_end) = changed_items(&self.items, &self.shown, &items, &rows);
            if start != old_end || start != new_end {
                // Rows inserted under the top spacer (an older page) while the view starts in
                // the spacer: the list would keep its offset and show the new rows. Anchor on
                // the first old row instead, so what was on screen stays put.
                let top = self.list.logical_scroll_top();
                let prepend = start == 1 && old_end == 1 && top.item_ix == 0;
                if old_end != new_end && old_end < self.items.len() {
                    self.keys_epoch += 1;
                }
                self.list.splice(start..old_end, new_end - start);
                if prepend && !self.list.is_following_tail() {
                    self.list.scroll_to(gpui_kit::ListOffset {
                        item_ix: new_end,
                        offset_in_item: px(0.),
                    });
                }
            }
        } else {
            self.keys_epoch += 1;
            self.list = ListState::new(items.len(), ListAlignment::Top, px(OVERDRAW));
            if self.measure_all {
                self.list = self.list.clone().measure_all();
            } else {
                self.list.set_follow_mode(FollowMode::Tail);
            }
            self.scroll.set_list(&self.list);
        }
        self.shown = Rc::new(rows);
        self.items = Rc::new(items);
        self.shown_for = Some(stamp);
        schedule
    }

    /// The live turn's header status, when one is drawn.
    pub fn live_header(&self) -> Option<&pc_timeline::rows::LiveStatus> {
        self.shown.iter().rev().find_map(|row| match &row.kind {
            RowKind::Header {
                status: HeaderStatus::Live(live),
                ..
            } => Some(live),
            _ => None,
        })
    }

    /// Flatten rows into list items, reusing parsed Markdown whose text is unchanged.
    fn items_for(&mut self, rows: &[Row], t: &Transcript) -> Vec<Item> {
        let mut parsed = HashMap::with_capacity(self.parsed.len());
        // The history gate sits above the column's top padding.
        let gate = rows
            .first()
            .is_some_and(|r| matches!(r.kind, RowKind::HistoryGate { .. }));
        let mut items = if gate {
            vec![Item::Row(0), Item::Top]
        } else {
            vec![Item::Top]
        };
        for (ix, row) in rows.iter().enumerate().skip(usize::from(gate)) {
            let RowKind::Assistant(a) = &row.kind else {
                items.push(Item::Row(ix));
                continue;
            };
            let settled = a.liveness == pc_timeline::Liveness::Settled;
            let mut first_part = true;
            for part in &a.parts {
                if !matches!(part.kind, BodyKind::Text { .. }) {
                    continue;
                }
                let full = part_text(t, part);
                let shown = self.reveal.shown(&part.key, full.len());
                let text = full.get(..shown).unwrap_or(full);
                let (mut inc, prev) = self.parsed.remove(&part.key).unwrap_or_default();
                let blocks = if inc.text() == text && !prev.is_empty() {
                    prev
                } else {
                    Rc::new(inc.update(text).to_vec())
                };
                let part_key: Rc<str> = Rc::from(part.key.as_str());
                let item = |index| {
                    Item::Block(BlockItem {
                        row: ix,
                        part: Rc::clone(&part_key),
                        blocks: Rc::clone(&blocks),
                        index,
                        first_part,
                        settled,
                    })
                };
                if blocks.is_empty() {
                    items.push(item(None));
                } else {
                    items.extend((0..blocks.len()).map(|i| item(Some(i))));
                }
                parsed.insert(part.key.clone(), (inc, blocks));
                first_part = false;
            }
            if a.error.is_some() || a.footer.is_some() {
                items.push(Item::End(ix));
            }
        }
        items.push(Item::Bottom);
        self.parsed = parsed;
        items
    }

    /// The current rows and items, shared with the item renderer.
    pub fn snapshot(&self) -> (Rc<Vec<Row>>, Rc<Vec<Item>>) {
        (Rc::clone(&self.shown), Rc::clone(&self.items))
    }
}

/// What an item needs besides itself.
pub struct ItemCx<'a> {
    pub rows: &'a [Row],
    pub t: &'a Transcript,
    pub logos: &'a Logos,
    pub now: Ms,
    pub viewport_height: f32,
    /// The assistant row under the pointer (its footer actions show).
    pub hovered: Option<&'a str>,
    pub reveal: &'a Reveal,
    pub bash_scroll: &'a BashScroll,
    /// The window scale factor (file-type icons rasterise at device pixels).
    pub scale: f32,
    /// The user message whose attachments popover is open.
    pub files_open: Option<&'a str>,
    /// The chat column's side padding.
    pub pad: f32,
    /// The list item being drawn (text selection keys).
    pub ix: u32,
    /// The live turn's status line.
    pub live: Option<&'a crate::live_status::LiveLabel>,
    pub notices: crate::notice_row::NoticeCx<'a>,
    pub arrivals: &'a crate::arrivals::Arrivals,
}

/// The provider whose logo item `item` shows, if any.
pub fn item_provider(item: &Item, rows: &[Row]) -> Option<String> {
    match item {
        Item::End(ix) => rows
            .get(*ix)
            .and_then(|row| providers(std::slice::from_ref(row)).pop()),
        _ => None,
    }
}

/// One list item: the top spacer (16 px under the header), a row, an assistant block or
/// footer, or the bottom spacer (the column's 24 px plus the web UI's `10vh` desktop runway).
pub fn render_item(item: &Item, c: &ItemCx, cx: &Context<Shell>) -> AnyElement {
    match item {
        Item::Top => div().h(px(16.)).into_any_element(),
        Item::Bottom => div()
            .h(px(24. + c.viewport_height * 0.1))
            .into_any_element(),
        Item::Row(ix) => match c.rows.get(*ix) {
            Some(row) => render_row(row, c, cx),
            None => div().into_any_element(),
        },
        Item::Block(b) => match c.rows.get(b.row) {
            Some(row) => column(c.pad)
                .child(assistant_block(
                    &row.key,
                    b,
                    &c.reveal.ink(&b.part),
                    c.ix,
                    cx,
                ))
                .into_any_element(),
            None => div().into_any_element(),
        },
        Item::End(ix) => match c.rows.get(*ix).map(|r| (&r.key, &r.kind)) {
            Some((key, RowKind::Assistant(a))) => column(c.pad)
                .child(assistant_end(
                    key,
                    a,
                    c.logos,
                    c.hovered == Some(key),
                    c.arrivals,
                    cx,
                ))
                .into_any_element(),
            _ => div().into_any_element(),
        },
    }
}

fn render_row(row: &Row, c: &ItemCx, cx: &Context<Shell>) -> AnyElement {
    let (t, now, bash_scroll, scale) = (c.t, c.now, c.bash_scroll, c.scale);
    {
        match &row.kind {
            RowKind::User {
                parts, created_at, ..
            } => column(c.pad)
                .child(user_row(
                    (&row.key, c.ix),
                    parts,
                    *created_at,
                    c.files_open == Some(row.key.as_str()),
                    t,
                    scale,
                    cx,
                ))
                .into_any_element(),
            RowKind::Header { status, toggle } => column(c.pad)
                .mt(px(8.))
                .mb(px(4.))
                .child(header(
                    row,
                    status,
                    *toggle,
                    (c.live, c.now),
                    c.arrivals
                        .chevron_deg(&row.key, *toggle == RailToggle::Open),
                    cx,
                ))
                .into_any_element(),
            RowKind::Rail {
                items,
                hidden_tools,
                ..
            } => {
                let turn = row.turn_id.clone().unwrap_or_default();
                let more = (*hidden_tools > 0).then(|| {
                    pc_ui::Button::new(
                        SharedString::from(format!("load-earlier-activity-{turn}")),
                        "Load earlier activity",
                    )
                    .variant(pc_ui::ButtonVariant::Ghost)
                    .size(pc_ui::ButtonSize::Xs)
                    .pad_x(6.)
                    .muted()
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal_tools(&turn, cx)))
                });
                column(c.pad)
                    .child(rail(items, more, t, now, scale, &c.notices, c.arrivals, cx))
                    .into_any_element()
            }
            // Drawn as `Item::Block`s and an `Item::End`.
            RowKind::Assistant(_) => div().into_any_element(),
            RowKind::Notice(notice)
            | RowKind::Ungrouped(pc_timeline::Ungrouped::Notice(notice)) => column(c.pad)
                .child(crate::notice_row::render(notice, &c.notices, cx))
                .into_any_element(),
            RowKind::LoadEarlierResponse { load_all, .. } => {
                let turn = row.turn_id.clone().unwrap_or_default();
                let all_turn = turn.clone();
                load_buttons(
                    c.pad,
                    ("load-earlier-response", "Load earlier response"),
                    load_all.then_some(("load-full-response", "Load full response")),
                    12.,
                    cx.listener(move |this, _, _, cx| this.reveal_assistants(&turn, false, cx)),
                    cx.listener(move |this, _, _, cx| this.reveal_assistants(&all_turn, true, cx)),
                )
            }
            RowKind::HistoryGate { turn_ids } => {
                let folded = turn_ids.len();
                load_buttons(
                    c.pad,
                    ("load-older-history", "Load older history"),
                    (folded > pc_timeline::disclosure::HISTORY_FOLD_REVEAL_BATCH)
                        .then_some(("load-all-history", "Load all history")),
                    16.,
                    cx.listener(move |this, _, _, cx| this.reveal_older_turns(folded, false, cx)),
                    cx.listener(move |this, _, _, cx| this.reveal_older_turns(folded, true, cx)),
                )
            }
            RowKind::Ungrouped(pc_timeline::Ungrouped::Bash(bash)) => column(c.pad)
                .child(bash_row(&row.key, bash, t, bash_scroll, cx))
                .into_any_element(),
            RowKind::Ungrouped(_) => div().into_any_element(),
        }
    }
}

/// `BashExecutionRow`: a user shell command (`!cmd`), live or recorded. The header names
/// the command with its marks; the output is plain text (no Markdown, no ANSI) in a
/// bordered box of at most 320 px.
fn bash_row(
    key: &str,
    bash: &pc_timeline::bash::BashRow,
    t: &Transcript,
    bash_scroll: &BashScroll,
    cx: &Context<Shell>,
) -> impl IntoElement + use<> {
    use pc_timeline::bash::{BASH_EXCLUDED, BASH_LABEL, BASH_TRUNCATED, BASH_TRUNCATED_NOTE};
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let mono = SharedString::from(ui.fonts.mono.clone());
    let described = p.c("tools-description");
    let subtle = p.c("subtle-foreground");
    // A `<pre>` draws no line after a final newline; a GPUI text block would.
    let raw = pc_timeline::bash_output(t, bash);
    let output = raw.strip_suffix('\n').unwrap_or(raw).to_string();
    let scroll = bash_scroll.handle(key, output.len());
    let mut marks: Vec<AnyElement> = Vec::new();
    let mut lead = false;
    if let Some(status) = &bash.status {
        let color = if status.is_error() {
            p.c("status-error")
        } else {
            described
        };
        marks.push(
            div()
                .flex_none()
                .typo(Typo::Micro)
                .text_color(color)
                .child(status.text())
                .into_any_element(),
        );
        lead = true;
    }
    if bash.truncated {
        let text = if lead {
            format!("· {BASH_TRUNCATED}")
        } else {
            BASH_TRUNCATED.to_string()
        };
        marks.push(
            div()
                .flex_none()
                .typo(Typo::Micro)
                .text_color(subtle)
                .child(text)
                .into_any_element(),
        );
        lead = true;
    }
    if bash.exclude_from_context {
        let text = if lead {
            format!("· {BASH_EXCLUDED}")
        } else {
            BASH_EXCLUDED.to_string()
        };
        marks.push(
            div()
                .flex_none()
                .typo(Typo::Micro)
                .text_color(subtle)
                .child(text)
                .into_any_element(),
        );
    }
    let session = t.session_id().to_string();
    let header = div()
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .py_1()
        .pl(px(1.))
        .pr_2()
        .child(
            div()
                .flex()
                .h(px(20.))
                .flex_none()
                .items_center()
                .child(Icon::new("terminal-box").size(14.).color(p.c("tools-icon"))),
        )
        .child(
            div()
                .flex_none()
                .typo(Typo::Markdown)
                .line_height(px(20.))
                .text_color(described)
                .child(BASH_LABEL),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(mono.clone())
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(p.c("foreground"))
                .child(bash.command.clone()),
        )
        .children(marks)
        .when(bash.running, |d| {
            d.child(
                div().ml_auto().child(
                    pc_ui::Button::new(SharedString::from(format!("bash-stop-{key}")), "Stop")
                        .variant(pc_ui::ButtonVariant::Ghost)
                        .size(pc_ui::ButtonSize::Xs)
                        .pad_x(6.)
                        .muted()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(live) = this.live.as_mut() {
                                live.abort_bash(&session);
                            }
                            cx.notify();
                        })),
                ),
            )
        });
    let note = bash.note.as_ref().map(|note| {
        let color = match note {
            pc_timeline::bash::BashNote::Failed(_) => p.c("status-error"),
            pc_timeline::bash::BashNote::PendingRecord => described,
        };
        div()
            .typo(Typo::Micro)
            .text_color(color)
            .child(note.text().to_string())
    });
    div()
        .py_1()
        .child(header)
        .when(bash.truncated, |d| {
            d.child(
                div()
                    .mt_1()
                    .typo(Typo::Micro)
                    .text_color(p.c("muted-foreground"))
                    .child(BASH_TRUNCATED_NOTE),
            )
        })
        .when(!output.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("bash-out-{key}")))
                    .my_1()
                    .max_h(px(320.))
                    .overflow_scroll()
                    .track_scroll(&scroll)
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.c("interactive-border"))
                    .bg(p.c("surface-elevated"))
                    .p_2()
                    .font_family(mono)
                    .text_size(px(13.))
                    .line_height(px(13. * 1.625))
                    .whitespace_nowrap()
                    .text_color(p.c("foreground"))
                    .child(output),
            )
        })
        .children(note)
}

type Click = Box<dyn Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static>;

/// `FoldedHistoryGate` and `TurnAssistantBlock`'s deferral: a secondary "load earlier" button
/// with the history icon and, for a long backlog, a ghost "load all" one (its
/// `text-[var(--surface-mutedForeground)]` names no variable, so it stays foreground); centred,
/// `py-4` / `py-3`. Their `rounded-full` loses to the squircle radius.
fn load_buttons(
    pad: f32,
    (id, label): (&'static str, &'static str),
    all: Option<(&'static str, &'static str)>,
    pad_y: f32,
    on_more: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
    on_all: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
) -> AnyElement {
    use pc_ui::text_button::{Button, Variant};
    let on_all: Click = Box::new(on_all);
    column(pad)
        .py(px(pad_y))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            Button::new(id, label)
                .variant(Variant::Secondary)
                .icon("history")
                .icon_size(14.)
                .on_click(on_more),
        )
        .when_some(all, move |d, (id, label)| {
            d.child(
                Button::new(id, label)
                    .variant(Variant::Ghost)
                    .pad_x(14.)
                    .on_click(on_all),
            )
        })
        .into_any_element()
}

/// The chat column: centred, at most 960 px, with the responsive side padding the composer
/// uses (`chat_column_padding`).
fn column(pad: f32) -> gpui_kit::Div {
    div().w_full().max_w(px(COLUMN_MAX)).mx_auto().px(px(pad))
}

fn md_ctx(cx: &App, highlight: bool, line_height: f32) -> MdCtx<'_> {
    let ui = Ui::get(cx);
    MdCtx {
        p: &ui.palette,
        sans: ui.fonts.sans.clone().into(),
        mono: ui.fonts.mono.clone().into(),
        highlight,
        ink: &[],
        muted: false,
        line_height,
        images: cx.try_global::<crate::md_images::MdImages>(),
        select: None,
    }
}

fn part_text<'a>(t: &'a Transcript, part: &BodyPart) -> &'a str {
    resolve_part(t, &part.part).map_or("", |p| p.text)
}

/// Right-aligned bubble (`max-w-[85%]`, `rounded-[12px_12px_4px_12px]`) and its hover actions.
fn user_row(
    (key, ix): (&str, u32),
    parts: &[BodyPart],
    created_at: Option<Ms>,
    files_open: bool,
    t: &Transcript,
    scale: f32,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let text: String = parts
        .iter()
        .filter(|b| matches!(b.kind, BodyKind::Text { .. } | BodyKind::Command(_)))
        .map(|b| part_text(t, b).trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    let group: SharedString = format!("user-{key}").into();
    let body = RichText::new(
        text.clone(),
        vec![RichRun {
            len: text.len(),
            font: gpui_kit::font(SharedString::from(ui.fonts.sans.clone())),
            size: 14.0,
            color: p.c("foreground"),
            background: None,
            underline: false,
            strikethrough: false,
        }],
        24.0,
    )
    .max_lines(2)
    .selectable((ix, 0));
    let bubble = div()
        .max_w_full()
        .px(px(20.))
        .pt(px(12.))
        .pb(px(16.))
        // `var(--chat-user-message-bg)`: the theme's own, else `surface.elevated`.
        .bg(p.c("chat-user-message-bg"))
        .border_1()
        .border_color(p.c("primary/5"))
        .rounded_tl(px(12.))
        .rounded_tr(px(12.))
        .rounded_br(px(4.))
        .rounded_bl(px(12.))
        .child(body);
    let files: Vec<&pc_timeline::body::FileChip> = parts
        .iter()
        .filter_map(|b| match &b.kind {
            BodyKind::File(f) => Some(f),
            _ => None,
        })
        .collect();
    let files = crate::message_files::trigger(key, &files, files_open, scale, cx);
    let actions = div()
        .flex()
        .items_start()
        .justify_end()
        .min_h(px(32.))
        .pt(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x_3()
                .gap_y_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .opacity(0.)
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .when_some(created_at, |d, ms| {
                            d.child(timestamp(format!("time-{key}"), ms, cx))
                        })
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(
                                    round_button(format!("revert-{key}"), "arrow-go-back", 14.)
                                        .tooltip("Revert to here", MESSAGE_TIP),
                                )
                                .child(
                                    round_button(format!("fork-{key}"), "git-branch", 14.)
                                        .tooltip("Fork to new session", MESSAGE_TIP),
                                )
                                .child(
                                    round_button(format!("copy-{key}"), "file-copy", 14.)
                                        .tooltip("Copy message", MESSAGE_TIP),
                                ),
                        ),
                )
                .children(files),
        );
    div()
        .id(SharedString::from(format!("row-{key}")))
        .group(group)
        .flex()
        .justify_end()
        .w_full()
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .max_w(gpui_kit::relative(0.85))
                .child(bubble)
                .child(actions),
        )
}

/// `TurnWorkingHeader`: the label, then ` · 1 file read …` in `subtle-foreground`, errors in
/// `status-error`, and a chevron when the turn has an activity rail to open.
fn header(
    row: &Row,
    status: &HeaderStatus,
    toggle: RailToggle,
    (live, now): (Option<&crate::live_status::LiveLabel>, Ms),
    chevron_deg: f32,
    cx: &Context<Shell>,
) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let has_rail = toggle != RailToggle::None;
    if let HeaderStatus::Live(_) = status {
        return live_header(row, live, now, toggle, chevron_deg, cx);
    }
    let Some(label) = status.label(has_rail) else {
        return div().into_any_element();
    };
    // `<span className="min-w-0 truncate">`: one line whose three parts share the ellipsis.
    let mut full = label.to_string();
    let mut highlights = Vec::new();
    highlights.push((
        0..full.len(),
        gpui_kit::HighlightStyle {
            color: Some(p.c("muted-foreground")),
            ..Default::default()
        },
    ));
    let mut part = |text: String, color: gpui_kit::Hsla, full: &mut String| {
        let start = full.len();
        full.push_str(&text);
        highlights.push((
            start..full.len(),
            gpui_kit::HighlightStyle {
                color: Some(color),
                ..Default::default()
            },
        ));
    };
    part(status.summary_text(), p.c("subtle-foreground"), &mut full);
    if let Some(failed) = status.failure_text() {
        part(failed, p.c("status-error"), &mut full);
    }
    let text = div()
        .min_w_0()
        .truncate()
        .text_color(p.c("muted-foreground"))
        .child(gpui_kit::StyledText::new(full).with_highlights(highlights));
    if !has_rail {
        return div()
            .flex()
            .items_center()
            .min_h(px(24.))
            .py(px(2.))
            .typo(Typo::Markdown)
            .child(text)
            .into_any_element();
    }
    let turn = row.turn_id.clone().unwrap_or_default();
    let group: SharedString = format!("turn-activity-{turn}").into();
    div()
        .flex()
        .items_center()
        .min_w_0()
        .min_h(px(24.))
        .py(px(2.))
        .child(
            div()
                .id(SharedString::from(format!("header-{turn}")))
                .group(group.clone())
                .flex()
                .items_center()
                .min_w_0()
                .max_w_full()
                .gap_1()
                .h(px(24.))
                .mx(px(-6.))
                .px(px(6.))
                .rounded(px(7.))
                .text_size(px(14.))
                .line_height(px(24.))
                .cursor_pointer()
                .hover(|s| s.bg(p.c("interactive-hover")))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_turn(&turn, cx)))
                .child(text)
                .child(
                    Icon::new("arrow-right-s")
                        .rotate(chevron_deg)
                        .size(16.)
                        .color(p.c("muted-foreground")),
                ),
        )
        .into_any_element()
}

/// A live turn's header: the status line, then its own chevron button when there is
/// activity to open (`h-6 w-6` ghost).
fn live_header(
    row: &Row,
    live: Option<&crate::live_status::LiveLabel>,
    now: Ms,
    toggle: RailToggle,
    chevron_deg: f32,
    cx: &Context<Shell>,
) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let turn = row.turn_id.clone().unwrap_or_default();
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .min_h(px(24.))
        .py(px(2.))
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .overflow_hidden()
                .children(live.map(|l| crate::live_status::render(l, now, cx))),
        )
        .when(toggle != RailToggle::None, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("header-{turn}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.c("interactive-hover")))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_turn(&turn, cx)))
                    .child(
                        Icon::new("arrow-right-s")
                            .rotate(chevron_deg)
                            .size(16.)
                            .color(p.c("muted-foreground")),
                    ),
            )
        })
        .into_any_element()
}

/// The open activity rail: an 18 px gutter with a 1 px rule, items `space-y-1`.
/// `more`: "Load earlier activity" above the list (`-ml-1.5 mb-0.5`), when tools are hidden.
#[allow(clippy::too_many_arguments)]
fn rail(
    items: &[RailItem],
    more: Option<pc_ui::Button>,
    t: &Transcript,
    now: Ms,
    scale: f32,
    notices: &crate::notice_row::NoticeCx,
    arrivals: &crate::arrivals::Arrivals,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let more = more.map(|b| div().flex().ml(px(-6.)).mb(px(2.)).child(b));
    let mut col = div().flex().flex_col().gap_1().w_full().min_w_0();
    for item in items {
        let el: AnyElement = match item {
            RailItem::Justification { part, .. } => {
                let text = resolve_part(t, part).map_or("", |p| p.text);
                let blocks = pc_markdown::parse(text);
                div()
                    .py_1()
                    .w_full()
                    .child(md_view::render(
                        &blocks,
                        &md_ctx(cx, true, RAIL_LH),
                        true,
                        cx,
                    ))
                    .into_any_element()
            }
            RailItem::Reasoning { id, part, .. } => {
                let text = resolve_part(t, part).map_or("", |p| p.text);
                div()
                    .opacity(arrivals.step_in(id))
                    .child(thinking_row(id, text, cx))
                    .into_any_element()
            }
            RailItem::Tool { id, view, .. } => div()
                .opacity(arrivals.step_in(id))
                .child(tool_row(id, view, now, scale, cx))
                .into_any_element(),
            RailItem::Notice(notice) => {
                crate::notice_row::render(notice, notices, cx).into_any_element()
            }
        };
        col = col.child(el);
    }
    div()
        .relative()
        .w_full()
        .min_w_0()
        .pl(px(18.))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(1.))
                .bg(p.c("border/70")),
        )
        .children(more)
        .child(col)
}

/// Tool-row frame: `py-1 pr-2 pl-px gap-x-1.5`, 14 px icon in a 14×20 box, 500-weight label.
/// A rail row's icon and title; `error` draws both in `status-error` (`TOOL_ERROR_*_STYLE`).
fn tool_frame(icon: &'static str, label: String, error: bool, cx: &App) -> gpui_kit::Div {
    let p = &Ui::get(cx).palette;
    let (icon_color, title_color) = if error {
        (p.c("status-error"), p.c("status-error"))
    } else {
        (p.c("muted-foreground"), p.c("foreground/90"))
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .w_full()
        .min_w_0()
        .py_1()
        .pr_2()
        .pl(px(1.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(14.))
                .h(px(20.))
                .child(Icon::new(icon).size(14.).color(icon_color)),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(title_color)
                .child(label),
        )
}

/// `ReasoningPart` collapsed: brain icon, "Thinking", then the first line in muted mono.
fn thinking_row(id: &str, text: &str, cx: &App) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    tool_frame("brain-ai-3", "Thinking".into(), false, cx)
        .id(SharedString::from(format!("thinking-{id}")))
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(SharedString::from(ui.fonts.mono.clone()))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(p.c("muted-foreground/80"))
                .opacity(0.8)
                .child(preview),
        )
}

fn tool_icon(icon: pc_timeline::tools::ToolIcon) -> &'static str {
    use pc_timeline::tools::ToolIcon as I;
    match icon {
        I::Pencil => "pencil",
        I::FileEdit => "file-edit",
        I::FileText => "file-text",
        I::Terminal => "terminal-box",
        I::Folder => "folder-6",
        I::MenuSearch => "menu-search",
        I::FileSearch => "file-search",
        I::Globe => "global",
        I::ListCheck => "list-check-3",
        I::ListCheck2 => "list-check-2",
        I::Book => "book",
        I::Agent => "ai-agent",
        I::PiChamber => "pichamber",
        I::Survey => "survey",
        I::Scan => "scan-2",
        I::FileList => "file-list-2",
        I::Task => "task",
        I::GitBranch => "git-branch",
        I::Tools => "tools",
    }
}

/// A tool call: icon, name, its argument (a mono chip, or a file path), diff stats, and the
/// duration at the right edge. Expandable rows put the argument in a `surface-subtle` chip.
fn tool_row(id: &str, view: &ToolView, now: Ms, scale: f32, cx: &App) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let mono = SharedString::from(ui.fonts.mono.clone());
    let expandable = view.layout == pc_timeline::tools::ToolLayout::Expandable;
    let mut arg = div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .overflow_hidden()
        .font_family(mono.clone())
        .text_size(px(13.))
        .line_height(px(20.));
    match (&view.justification, &view.description) {
        (Some(j), _) => {
            arg = arg.text_color(p.c("muted-foreground/80")).child(j.clone());
        }
        (None, Some(ToolDescription::Text(text))) => {
            arg = arg
                .text_color(p.c("muted-foreground/80"))
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text.clone());
        }
        (None, Some(ToolDescription::Path(path))) => {
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            arg = arg
                .child(crate::file_icons::file_type_icon(path, 14., !p.dark, scale))
                .child(div().text_color(p.c("foreground")).child(name));
        }
        (None, None) => {}
    }
    if let Some(diff) = view.diff {
        let stat = |text: String, color| {
            div()
                .text_size(px(12.8))
                .line_height(px(12.8))
                .text_color(color)
                .child(text)
        };
        arg = arg.child(
            div()
                .flex()
                .items_center()
                .child(stat(format!("+{}", diff.added), p.c("status-success")))
                .child(stat("/".into(), p.c("muted-foreground/80")))
                .child(stat(format!("-{}", diff.removed), p.c("status-error"))),
        );
    } else if let Some(lines) = view.write_lines {
        arg = arg.child(
            div()
                .text_size(px(12.8))
                .line_height(px(12.8))
                .text_color(p.c("status-success"))
                .child(format!("+{lines}")),
        );
    }
    let has_arg = view.justification.is_some() || view.description.is_some();
    let arg = if expandable && has_arg {
        div().flex().flex_1().min_w_0().items_center().child(
            arg.max_w_full()
                .px(px(6.))
                .py(px(2.))
                .rounded(px(7.))
                .bg(p.c("surface-subtle")),
        )
    } else {
        div().flex().flex_1().min_w_0().items_center().child(arg)
    };
    let duration = view.started_at.map(|start| {
        div()
            .ml_auto()
            .flex_none()
            .font_family(mono.clone())
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(p.c("subtle-foreground"))
            .child(format_tool_duration(start, view.ended_at, now))
    });
    tool_frame(
        tool_icon(view.icon),
        view.display_name.clone(),
        view.is_error(),
        cx,
    )
    .id(SharedString::from(format!("tool-{id}")))
    .rounded(px(7.))
    .when(expandable, |d| {
        d.cursor_pointer().hover(|s| s.bg(p.c("interactive-hover")))
    })
    .child(arg)
    .children(duration)
}

/// The message actions' tooltips: `sideOffset={6}` on the default (top) side.
const MESSAGE_TIP: pc_ui::Placement = pc_ui::Placement::new(pc_ui::Side::Top, 6.);

/// `rounded-full` 32 px icon buttons of the message actions.
fn round_button(id: String, icon: &'static str, icon_size: f32) -> IconButton {
    IconButton::new(SharedString::from(id), icon)
        .size(32.)
        .icon_size(icon_size)
        .radius(16.)
}

/// The message time, with the same text as a tooltip (`TooltipContent` on the default side).
fn timestamp(id: String, ms: f64, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let text = display_time(ms);
    div()
        .id(SharedString::from(id))
        .tip(text.clone(), pc_ui::Placement::default())
        .flex()
        .items_center()
        .gap_1()
        .typo(Typo::Meta)
        .text_color(p.c("muted-foreground"))
        .child(Icon::new("time").size(14.).color(p.c("muted-foreground")))
        .child(text)
}

/// `formatTimestampForDisplay` in local time: the time today, `Yesterday 2:05 PM`,
/// `Mar 4, 2:05 PM`, or with the year when it differs.
fn display_time(ms: f64) -> String {
    use chrono::{Local, Offset, TimeZone};
    let Some(t) = Local.timestamp_millis_opt(ms as i64).single() else {
        return String::new();
    };
    let offset = t.offset().fix().local_minus_utc() / 60;
    let now = chrono::Utc::now().timestamp_millis() as f64;
    pc_timeline::time_format::format_timestamp(
        ms,
        now,
        offset,
        pc_timeline::time_format::TimeFormat::Auto,
    )
}

/// `fixture-model` -> `Fixture Model`, until the providers catalog supplies display names.
pub fn model_label(model_id: &str) -> String {
    model_id
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One Markdown block of an assistant text part. Parts are `pt-3 pb-1` (`gap-2` apart); blocks
/// inside collapse margins like siblings (`md_view::render`), the last one's bottom dropped.
fn assistant_block(
    key: &str,
    b: &BlockItem,
    ink: &[(std::ops::Range<usize>, f32)],
    ix: u32,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let key = key.to_string();
    let next = std::cell::Cell::new(0);
    let (el, top) = match b.block() {
        Some(block) => {
            let mut m = md_ctx(cx, b.settled, BODY_LH);
            m.ink = ink;
            m.select = Some((ix, &next));
            let (el, top) = md_view::render_block(block, &m, cx);
            (Some(el), top)
        }
        None => (None, 0.0),
    };
    let pad_top = match b.prev_bottom() {
        Some(prev) => prev.max(top),
        None => 12.0 + top,
    };
    let gap = if b.first() && !b.first_part { 8.0 } else { 0.0 };
    div()
        .id(SharedString::from(format!(
            "blk-{key}-{:p}-{}",
            Rc::as_ptr(&b.blocks),
            b.index.unwrap_or(0)
        )))
        .w_full()
        .min_w_0()
        .mt(px(gap))
        .pt(px(pad_top))
        .when(b.last(), |d| d.pb(px(4.)))
        .children(el)
        .on_hover(
            cx.listener(move |this, hovered: &bool, _, cx| {
                this.hover_assistant(&key, *hovered, cx)
            }),
        )
}

/// An assistant row's error banner and footer.
fn assistant_end(
    key: &str,
    a: &AssistantRow,
    logos: &Logos,
    hovered: bool,
    arrivals: &crate::arrivals::Arrivals,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let banner = a.error.as_ref().map(|e| {
        let (icon, bg, border, fg) = match e.tone {
            BannerTone::Error => (
                "error-warning",
                "status-error-background",
                "status-error-border",
                "status-error",
            ),
            BannerTone::Info => (
                "information",
                "status-info-background",
                "status-info-border",
                "status-info",
            ),
        };
        let blocks = pc_markdown::parse(&e.text);
        div()
            .mt(px(12.))
            .p(px(12.))
            .rounded(px(9.))
            .border_1()
            .border_color(p.c(border))
            .bg(p.c(bg))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(icon).size(16.).color(p.c(fg)))
                    .child(div().flex_1().min_w_0().child(md_view::render(
                        &blocks,
                        &md_ctx(cx, true, BODY_LH),
                        true,
                        cx,
                    ))),
            )
    });
    let group: SharedString = format!("assistant-{key}").into();
    let hover_key = key.to_string();
    div()
        .id(SharedString::from(format!("row-{key}")))
        .group(group.clone())
        .w_full()
        .flex()
        .flex_col()
        .children(banner)
        .when_some(a.footer.as_ref(), |d, f| {
            let logo = f
                .facts
                .model
                .as_ref()
                .and_then(|m| logos.get(&m.provider_id))
                .cloned();
            let (opacity, dy) = arrivals.footer_in(key);
            d.child(
                div()
                    .relative()
                    .top(px(dy))
                    .opacity(opacity)
                    .child(footer(key, f, logo, group, hovered, cx)),
            )
        })
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.hover_assistant(&hover_key, *hovered, cx)
        }))
}

fn footer(
    key: &str,
    f: &Footer,
    logo: Option<std::sync::Arc<gpui_kit::Image>>,
    group: SharedString,
    hovered: bool,
    cx: &App,
) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let muted = p.c("muted-foreground");
    let meta = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .typo(Typo::Meta)
        .text_color(muted)
        // The provider logo (bundled or models.dev); `brain-ai-3` when there is none, as React
        // falls back when the image fails to load.
        .when_some(f.facts.model.as_ref(), |d, model| {
            let icon = match logo {
                Some(image) => gpui_kit::img(image)
                    .size(px(14.))
                    .flex_none()
                    .into_any_element(),
                None => Icon::new("brain-ai-3")
                    .size(14.)
                    .color(muted)
                    .into_any_element(),
            };
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon)
                    .child(model_label(&model.model_id)),
            )
        })
        .when_some(f.facts.variant.clone(), |d, variant| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Icon::new("brain-ai-3").size(14.).color(muted))
                    .child(variant),
            )
        })
        .when_some(f.timestamp, |d, ms| {
            d.child(timestamp(format!("atime-{key}"), ms, cx))
        });
    div()
        .mt(px(8.))
        .mb(px(4.))
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(32.))
        .child(meta)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                // The message is several list items; hovering any of them shows the actions.
                .opacity(if hovered { 1. } else { 0. })
                .group_hover(group, |s| s.opacity(1.))
                .child(
                    round_button(format!("afork-{key}"), "git-branch", 14.)
                        .tooltip("Fork to new session", MESSAGE_TIP),
                )
                .child(
                    round_button(format!("acopy-{key}"), "file-copy", 14.)
                        .tooltip("Copy answer", MESSAGE_TIP),
                )
                .child(
                    round_button(format!("aimg-{key}"), "image-download", 16.)
                        .tooltip("Save as image", MESSAGE_TIP),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(md: &str) -> Vec<Item> {
        let blocks: Rc<Vec<Arc<Block>>> =
            Rc::new(pc_markdown::parse(md).into_iter().map(Arc::new).collect());
        let mut items = vec![Item::Top];
        items.extend((0..blocks.len()).map(|i| {
            Item::Block(BlockItem {
                row: 0,
                part: Rc::from("p"),
                blocks: Rc::clone(&blocks),
                index: Some(i),
                first_part: true,
                settled: false,
            })
        }));
        items.push(Item::Bottom);
        items
    }

    #[test]
    fn streaming_splices_only_the_growing_tail() {
        let old = blocks("One.\n\nTwo");
        let new = blocks("One.\n\nTwo and more.\n\nThree.");
        // Top, "One." kept; "Two" replaced by two blocks; Bottom kept.
        assert_eq!(changed_items(&old, &[], &new, &[]), (2, 3, 4));
        assert_eq!(changed_items(&new, &[], &new, &[]), (5, 5, 5));
    }

    #[test]
    fn margins_change_the_next_block() {
        // Paragraph → heading changes the gap above the following block, so it is replaced too.
        let old = blocks("A\n\nB");
        let new = blocks("# A\n\nB");
        assert_eq!(changed_items(&old, &[], &new, &[]), (1, 3, 3));
    }

    #[test]
    fn an_older_page_folding_more_turns_leaves_the_gate_alone() {
        let gate = |n: usize| Row {
            key: "history-gate".into(),
            turn_id: None,
            kind: RowKind::HistoryGate {
                turn_ids: (0..n).map(|i| i.to_string()).collect(),
            },
        };
        let items = vec![Item::Row(0), Item::Top, Item::Bottom];
        // 25 folded turns become 67: nothing to splice.
        assert_eq!(
            changed_items(&items, &[gate(25)], &items, &[gate(67)]),
            (3, 3, 3)
        );
        // Two folded turns become three: "Load all history" appears.
        assert_eq!(
            changed_items(&items, &[gate(2)], &items, &[gate(3)]),
            (0, 1, 1)
        );
    }

    #[test]
    fn labels() {
        assert_eq!(model_label("fixture-model"), "Fixture Model");
    }
}
