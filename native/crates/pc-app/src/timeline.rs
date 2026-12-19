//! The chat transcript: user bubbles, the turn's "Worked for" line, assistant Markdown and the
//! message footer. Geometry follows the React layout dump of the `markdown` fixture
//! (`chat-message-column`: max 960 px, centred, `px-6`; 16 px above the first row).
//!
//! This is the static renderer. Streaming reveal, virtualization (N1.7) and the turn view-model
//! from `pc-timeline` plug in here.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, div, px,
};
use pc_sync::model::{Message, PartBody, Role};
use pc_ui::{Icon, IconButton, RichRun, RichText, Typo, TypoExt, Ui};

use crate::md_view::{self, MdCtx};

/// `max-w-[960px]` of `.chat-message-column`.
const COLUMN_MAX: f32 = 960.0;

/// A rendered transcript row: a message with what React draws around it.
pub fn render(messages: &[&Message], cx: &App) -> AnyElement {
    let mut col = div().flex().flex_col().w_full().pt(px(16.)).pb(px(24.));
    for (i, m) in messages.iter().enumerate() {
        match m.role {
            Role::User => {
                col = col.child(column().child(user_row(m, cx)));
                // The turn header sits 8 px under the user row (`space-y-2` of the turn).
                if let Some(next) = messages.get(i + 1)
                    && next.role == Role::Assistant
                    && !next.streaming
                {
                    col = col.child(
                        column()
                            .mt(px(8.))
                            .mb(px(4.))
                            .child(worked_for(m, next, cx)),
                    );
                }
            }
            Role::Assistant => col = col.child(column().child(assistant(m, cx))),
            Role::Extension => {}
        }
    }
    col.into_any_element()
}

fn column() -> gpui_kit::Div {
    div().w_full().max_w(px(COLUMN_MAX)).mx_auto().px(px(24.))
}

/// `formatTurnDuration` (`message/turnDuration.ts`): `2.7s` under a minute, then `1m 5s`.
fn format_duration(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.1);
    if s < 60.0 {
        format!("{s:.1}s")
    } else {
        format!("{}m {}s", (s / 60.0).floor(), (s % 60.0).round())
    }
}

fn worked_for(user: &Message, reply: &Message, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let ms = reply
        .duration_ms
        .unwrap_or(reply.created_at - user.created_at)
        .max(0.0);
    div().flex().items_center().min_h(px(24.)).py(px(2.)).child(
        div()
            .typo(Typo::Markdown)
            .text_color(p.c("muted-foreground"))
            .child(format!("Worked for {}", format_duration(ms))),
    )
}

fn md_ctx<'a>(cx: &'a App, highlight: bool) -> MdCtx<'a> {
    let ui = Ui::get(cx);
    MdCtx {
        p: &ui.palette,
        sans: ui.fonts.sans.clone().into(),
        mono: ui.fonts.mono.clone().into(),
        highlight,
        ink: &[],
        muted: false,
    }
}

/// Right-aligned bubble (`max-w-[85%]`, `rounded-[12px_12px_4px_12px]`) and its hover actions.
fn user_row(m: &Message, cx: &App) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let group: SharedString = format!("user-{}", m.row_key).into();
    let text = RichText::new(
        m.text.trim_end().to_string(),
        vec![RichRun {
            len: m.text.trim_end().len(),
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
        .child(text);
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
                .child(timestamp(m.created_at, cx))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(round_button(
                            format!("revert-{}", m.row_key),
                            "arrow-go-back",
                            14.,
                        ))
                        .child(round_button(
                            format!("fork-{}", m.row_key),
                            "git-branch",
                            14.,
                        ))
                        .child(round_button(
                            format!("copy-{}", m.row_key),
                            "file-copy",
                            14.,
                        )),
                ),
        );
    div()
        .id(SharedString::from(format!("user-row-{}", m.row_key)))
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

fn assistant(m: &Message, cx: &App) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let group: SharedString = format!("assistant-{}", m.row_key).into();
    let mut body = div().flex().flex_col().w_full().gap_2();
    for part in &m.parts {
        if let PartBody::Text(t) = &part.body {
            let blocks = pc_markdown::parse(t.as_str());
            body = body.child(div().w_full().min_w_0().pt(px(12.)).pb(px(4.)).child(
                md_view::render(&blocks, &md_ctx(cx, !m.streaming), false, cx),
            ));
        }
    }
    if m.parts.is_empty() && !m.text.is_empty() {
        let blocks = pc_markdown::parse(&m.text);
        body = body.child(div().w_full().pt(px(12.)).pb(px(4.)).child(md_view::render(
            &blocks,
            &md_ctx(cx, !m.streaming),
            false,
            cx,
        )));
    }
    let muted = p.c("muted-foreground");
    let meta = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .typo(Typo::Meta)
        .text_color(muted)
        // TODO(N1.6): the provider logo from models.dev (cached like project favicons); React
        // falls back to `brain-ai-3` when it fails to load.
        .when_some(m.model.as_ref(), |d, model| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(Icon::new("brain-ai-3").size(14.).color(muted))
                    .child(model_label(&model.model_id)),
            )
        })
        .child(timestamp(m.created_at, cx));
    let footer = div()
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
                .group_hover(group.clone(), |s| s.opacity(1.))
                .child(round_button(
                    format!("afork-{}", m.row_key),
                    "git-branch",
                    14.,
                ))
                .child(round_button(
                    format!("acopy-{}", m.row_key),
                    "file-copy",
                    14.,
                ))
                .child(round_button(
                    format!("aimg-{}", m.row_key),
                    "image-download",
                    16.,
                )),
        );
    div()
        .id(SharedString::from(format!("assistant-row-{}", m.row_key)))
        .group(group)
        .w_full()
        .flex()
        .flex_col()
        .child(body)
        .when(!m.streaming, |d| d.child(footer))
        .font_weight(FontWeight::NORMAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(format_duration(2738.0), "2.7s");
        assert_eq!(format_duration(65_000.0), "1m 5s");
        assert_eq!(model_label("fixture-model"), "Fixture Model");
    }
}
