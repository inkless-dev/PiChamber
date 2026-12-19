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
use pc_sync::Transcript;
use pc_sync::model::Ms;
use pc_timeline::rows::{AssistantRow, Footer};
use pc_timeline::tool_format::format_tool_duration;
use pc_timeline::{
    BannerTone, BodyKind, BodyPart, HeaderStatus, ProjectOptions, RailItem, RailToggle, Row,
    RowKind, TimelineCache, ToolDescription, ToolView, ViewStates, resolve_part,
};
use pc_ui::{Icon, IconButton, RichRun, RichText, Typo, TypoExt, Ui};

use crate::md_view::{self, MdCtx};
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

/// One session's projection plus its per-turn view state (rail disclosure).
#[derive(Default)]
pub struct TimelineState {
    cache: TimelineCache,
    pub views: ViewStates,
    session: Option<String>,
    version: Option<u64>,
    /// Open every rail (`--expand`, for parity captures).
    pub expand_all: bool,
}

impl TimelineState {
    /// Rows for `t`, re-projecting only when the transcript changed.
    pub fn rows(&mut self, t: &Transcript) -> Vec<Row> {
        if self.session.as_deref() != Some(t.session_id()) {
            self.cache.clear();
            self.views = ViewStates::default();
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

    pub fn toggle(&mut self, turn_id: &str) {
        if let Some(view) = self.views.turns.get_mut(turn_id) {
            view.disclosure.toggle();
        }
    }
}

pub fn render(
    rows: &[Row],
    t: &Transcript,
    logos: &Logos,
    now: Ms,
    cx: &Context<Shell>,
) -> AnyElement {
    let mut col = div().flex().flex_col().w_full().pt(px(16.)).pb(px(24.));
    for row in rows {
        let el: AnyElement = match &row.kind {
            RowKind::User {
                parts, created_at, ..
            } => column()
                .child(user_row(&row.key, parts, *created_at, t, cx))
                .into_any_element(),
            RowKind::Header { status, toggle } => column()
                .mt(px(8.))
                .mb(px(4.))
                .child(header(row, status, *toggle, cx))
                .into_any_element(),
            RowKind::Rail { open: false, .. } => continue,
            RowKind::Rail { items, .. } => {
                column().child(rail(items, t, now, cx)).into_any_element()
            }
            RowKind::Assistant(a) => column()
                .child(assistant(&row.key, a, t, logos, cx))
                .into_any_element(),
            RowKind::Notice(notice) => column()
                .child(muted_line(format!("{notice:?}"), cx))
                .into_any_element(),
            RowKind::LoadEarlierResponse { hidden, .. } => column()
                .child(muted_line(format!("Load earlier response ({hidden})"), cx))
                .into_any_element(),
            RowKind::HistoryGate { turn_ids } => column()
                .child(muted_line(format!("{} earlier turns", turn_ids.len()), cx))
                .into_any_element(),
            RowKind::Ungrouped(_) => continue,
        };
        col = col.child(el);
    }
    col.into_any_element()
}

fn column() -> gpui_kit::Div {
    div().w_full().max_w(px(COLUMN_MAX)).mx_auto().px(px(24.))
}

fn muted_line(text: String, cx: &App) -> impl IntoElement {
    div()
        .typo(Typo::Markdown)
        .text_color(Ui::get(cx).palette.c("muted-foreground"))
        .child(text)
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
    }
}

fn part_text<'a>(t: &'a Transcript, part: &BodyPart) -> &'a str {
    resolve_part(t, &part.part).map_or("", |p| p.text)
}

/// Right-aligned bubble (`max-w-[85%]`, `rounded-[12px_12px_4px_12px]`) and its hover actions.
fn user_row(
    key: &str,
    parts: &[BodyPart],
    created_at: Option<Ms>,
    t: &Transcript,
    cx: &App,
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
    .max_lines(2);
    let bubble = div()
        .max_w_full()
        .px(px(20.))
        .pt(px(12.))
        .pb(px(16.))
        .bg(p.c("surface-elevated"))
        .border_1()
        .border_color(p.c("primary/5"))
        .rounded_tl(px(12.))
        .rounded_tr(px(12.))
        .rounded_br(px(4.))
        .rounded_bl(px(12.))
        .child(body);
    let actions = div()
        .flex()
        .items_start()
        .justify_end()
        .min_h(px(32.))
        .pt(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .opacity(0.)
                .group_hover(group.clone(), |s| s.opacity(1.))
                .when_some(created_at, |d, ms| d.child(timestamp(ms, cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(round_button(format!("revert-{key}"), "arrow-go-back", 14.))
                        .child(round_button(format!("fork-{key}"), "git-branch", 14.))
                        .child(round_button(format!("copy-{key}"), "file-copy", 14.)),
                ),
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
fn header(row: &Row, status: &HeaderStatus, toggle: RailToggle, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let has_rail = toggle != RailToggle::None;
    let Some(label) = status.label(has_rail) else {
        return div().into_any_element();
    };
    let text = div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(div().text_color(p.c("muted-foreground")).child(label))
        .child(
            div()
                .text_color(p.c("subtle-foreground"))
                .child(status.summary_text()),
        )
        .when_some(status.failure_text(), |d, failed| {
            d.child(div().text_color(p.c("status-error")).child(failed))
        });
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
    let open = toggle == RailToggle::Open;
    let group: SharedString = format!("turn-activity-{turn}").into();
    div()
        .flex()
        .items_center()
        .min_h(px(24.))
        .py(px(2.))
        .child(
            div()
                .id(SharedString::from(format!("header-{turn}")))
                .group(group.clone())
                .flex()
                .items_center()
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
                    Icon::new(if open {
                        "arrow-down-s"
                    } else {
                        "arrow-right-s"
                    })
                    .size(16.)
                    .color(p.c("muted-foreground")),
                ),
        )
        .into_any_element()
}

/// The open activity rail: an 18 px gutter with a 1 px rule, items `space-y-1`.
fn rail(items: &[RailItem], t: &Transcript, now: Ms, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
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
                thinking_row(id, text, cx).into_any_element()
            }
            RailItem::Tool { id, view, .. } => tool_row(id, view, now, cx).into_any_element(),
            RailItem::Notice(notice) => muted_line(format!("{notice:?}"), cx).into_any_element(),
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
        .child(col)
}

/// Tool-row frame: `py-1 pr-2 pl-px gap-x-1.5`, 14 px icon in a 14×20 box, 500-weight label.
fn tool_frame(icon: &'static str, label: String, cx: &App) -> gpui_kit::Div {
    let p = &Ui::get(cx).palette;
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
                .child(Icon::new(icon).size(14.).color(p.c("muted-foreground"))),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.c("foreground/90"))
                .child(label),
        )
}

/// `ReasoningPart` collapsed: brain icon, "Thinking", then the first line in muted mono.
fn thinking_row(id: &str, text: &str, cx: &App) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    tool_frame("brain-ai-3", "Thinking".into(), cx)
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
fn tool_row(id: &str, view: &ToolView, now: Ms, cx: &App) -> impl IntoElement {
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
                .child(
                    Icon::new("file-text")
                        .size(14.)
                        .color(p.c("muted-foreground/80")),
                )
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
    tool_frame(tool_icon(view.icon), view.display_name.clone(), cx)
        .id(SharedString::from(format!("tool-{id}")))
        .rounded(px(7.))
        .when(expandable, |d| {
            d.cursor_pointer().hover(|s| s.bg(p.c("interactive-hover")))
        })
        .child(arg)
        .children(duration)
}

/// `rounded-full` 32 px icon buttons of the message actions.
fn round_button(id: String, icon: &'static str, icon_size: f32) -> IconButton {
    IconButton::new(SharedString::from(id), icon)
        .size(32.)
        .icon_size(icon_size)
        .radius(16.)
}

fn timestamp(ms: f64, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    div()
        .flex()
        .items_center()
        .gap_1()
        .typo(Typo::Meta)
        .text_color(p.c("muted-foreground"))
        .child(Icon::new("time").size(14.).color(p.c("muted-foreground")))
        .child(clock_time(ms))
}

/// `h:mm AM` in local time, as `toLocaleTimeString([], {hour: 'numeric', minute: '2-digit'})`
/// renders in an en-US locale.
fn clock_time(ms: f64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%-I:%M %p").to_string(),
        None => String::new(),
    }
}

/// `fixture-model` -> `Fixture Model`, until the providers catalog supplies display names.
fn model_label(model_id: &str) -> String {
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

fn assistant(
    key: &str,
    a: &AssistantRow,
    t: &Transcript,
    logos: &Logos,
    cx: &App,
) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let settled = a.liveness == pc_timeline::Liveness::Settled;
    let mut body = div().flex().flex_col().w_full().gap_2();
    for part in &a.parts {
        if let BodyKind::Text { .. } = part.kind {
            let blocks = pc_markdown::parse(part_text(t, part));
            body = body.child(div().w_full().min_w_0().pt(px(12.)).pb(px(4.)).child(
                md_view::render(&blocks, &md_ctx(cx, settled, BODY_LH), false, cx),
            ));
        }
    }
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
    div()
        .id(SharedString::from(format!("row-{key}")))
        .group(group.clone())
        .w_full()
        .flex()
        .flex_col()
        .child(body)
        .children(banner)
        .when_some(a.footer.as_ref(), |d, f| {
            let logo = f
                .facts
                .model
                .as_ref()
                .and_then(|m| logos.get(&m.provider_id))
                .cloned();
            d.child(footer(key, f, logo, group, cx))
        })
}

fn footer(
    key: &str,
    f: &Footer,
    logo: Option<std::sync::Arc<gpui_kit::Image>>,
    group: SharedString,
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
        .when_some(f.timestamp, |d, ms| d.child(timestamp(ms, cx)));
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
                .opacity(0.)
                .group_hover(group, |s| s.opacity(1.))
                .child(round_button(format!("afork-{key}"), "git-branch", 14.))
                .child(round_button(format!("acopy-{key}"), "file-copy", 14.))
                .child(round_button(format!("aimg-{key}"), "image-download", 16.)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(model_label("fixture-model"), "Fixture Model");
    }
}
