//! `ExtensionNoticeRow`: a live extension notice (`ctx.ui.notify`) in the transcript. A
//! tool-row style header (level icon, "Notice" / "Warning" / "Error", "Extension"), the
//! message as mono ANSI lines in a bordered box, buttons for the links in it, and past 12
//! lines a Show more toggle.

use std::collections::HashSet;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use pc_ext::feeds::notice_view;
use pc_ext::open_request::describe_open_request_url;
use pc_timeline::turns::TurnNotice;
use pc_ui::{ButtonSize, ButtonVariant, Icon, Typo, TypoExt, Ui};

use crate::shell::Shell;

/// What the rows need besides the notice.
pub struct NoticeCx<'a> {
    /// Notices showing all their lines.
    pub open: &'a HashSet<String>,
    /// Server-local links can open: the server runs on this machine. React opens them in
    /// the PiChamber browser, which the native app doesn't have yet; the system browser
    /// reaches them only when the server is local.
    pub local_links: bool,
}

pub fn render(notice: &TurnNotice, ncx: &NoticeCx, cx: &Context<Shell>) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let mono = SharedString::from(ui.fonts.mono.clone());
    let view = notice_view(&notice.level, &notice.text, false, ncx.local_links);
    let meta = view.meta;
    let expanded = ncx.open.contains(&notice.id);
    let label_color = match meta.label_token {
        Some(token) => p.c(token),
        None => p.mix("tools-title", 72., Some("tools-description")),
    };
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
                .child(Icon::new(meta.icon).size(14.).color(p.c(meta.icon_token))),
        )
        .child(
            div()
                .flex_none()
                .typo(Typo::Markdown)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .line_height(px(20.))
                .text_color(label_color)
                .child(meta.label),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(mono.clone())
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(p.c("tools-description"))
                .child("Extension"),
        );
    let id = notice.id.clone();
    let lines = view
        .visible_lines(expanded)
        .iter()
        .enumerate()
        .map(|(i, line)| {
            div()
                .min_h(px(13. * 1.25))
                .child(crate::ansi_text::ansi_text(
                    SharedString::from(format!("notice-{id}-{i}")),
                    line,
                    false,
                    p,
                ))
        });
    let body = div()
        .id(SharedString::from(format!("notice-body-{}", notice.id)))
        .my_1()
        .max_h(px(320.))
        .overflow_scroll()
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
        .children(lines);
    let small = |id: SharedString, label: String| {
        pc_ui::Button::new(id, label)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Xs)
            .height(20.)
            .pad_x(6.)
            .typo(Typo::Micro)
            .muted()
    };
    let links = (!view.urls.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .gap_1()
            .children(view.urls.iter().enumerate().map(|(i, url)| {
                let target = url.clone();
                small(
                    SharedString::from(format!("notice-open-{}-{i}", notice.id)),
                    format!("Open {}", describe_open_request_url(url)),
                )
                .on_click(move |_, _, cx: &mut App| open_link(&target, cx))
            }))
    });
    let toggle_id = notice.id.clone();
    div()
        .py_1()
        .w_full()
        .min_w_0()
        .child(header)
        .child(body)
        .children(links)
        .when(view.clamped, |d| {
            // Inline-flex in React: it sits at the start, not stretched.
            d.child(
                div().flex().child(
                    small(
                        SharedString::from(format!("notice-more-{}", notice.id)),
                        if expanded { "Show less" } else { "Show more" }.to_string(),
                    )
                    .icon(if expanded {
                        "arrow-down-s"
                    } else {
                        "arrow-right-s"
                    })
                    .icon_size(12.)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_notice(&toggle_id, cx);
                    })),
                ),
            )
        })
}

/// External links, and server-local ones offered because the server is on this machine,
/// both open in the system browser.
fn open_link(url: &str, cx: &mut App) {
    cx.open_url(url);
}
