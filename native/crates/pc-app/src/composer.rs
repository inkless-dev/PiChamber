//! Composer frame (`ChatInput.tsx`, desktop stacked layout): the elevated rounded box with the
//! editor area on top and the controls row below. The editor itself arrives with N1.8; this
//! draws the empty state.

use gpui_kit::{App, BoxShadow, IntoElement, ParentElement, Styled, div, point, px};
use pc_ui::tokens::chrome::{CHAT_COLUMN_MAX, chat_column_padding};
use pc_ui::{Icon, IconButton, Tone, Typo, TypoExt, Ui};

/// `chatInputRadius` on desktop.
const RADIUS: f32 = 24.0;
const PLACEHOLDER: &str = "Ask anything. @ files, / commands, ! shell, # snippets";

pub fn render(viewport_width: f32, focused: bool, cx: &App) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let pad = chat_column_padding(viewport_width, ui.spacing.padding_scale);
    let mut shadows = vec![
        // shadow-[0_0_0_1px_rgb(0_0_0_/_0.03),0_6px_20px_-6px_rgb(0_0_0_/_0.16)]
        BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., 0.03),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        },
        BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., 0.16),
            offset: point(px(0.), px(6.)),
            blur_radius: px(20.),
            spread_radius: px(-6.),
            inset: false,
        },
    ];
    if focused {
        // focus-within:ring-1 ring-primary/30
        shadows.push(BoxShadow {
            color: p.c("primary/30"),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        });
    }
    let editor = div()
        .flex_1()
        .min_h_0()
        .pt_3()
        .px_3()
        .pb_2()
        .text_size(px(14.))
        .line_height(px(21.))
        .text_color(p.c("muted-foreground"))
        .child(PLACEHOLDER);
    let model = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .child(
            Icon::new("pencil-ai")
                .size(14.)
                .color(p.c("muted-foreground")),
        )
        .child(
            div()
                .typo(Typo::Meta)
                .text_color(p.c("foreground"))
                .child("Select model"),
        )
        .child(
            Icon::new("arrow-down-s")
                .size(14.)
                .color(p.c("muted-foreground")),
        );
    let controls = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .px_3()
        .py_2()
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(
                    IconButton::new("attach", "add-circle")
                        .size(24.)
                        .icon_size(18.)
                        .tone(Tone::Foreground)
                        .radius(0.),
                )
                .child(model),
        )
        .child(
            div().opacity(0.3).child(
                IconButton::new("send", "send-plane-2")
                    .size(24.)
                    .tone(Tone::Foreground)
                    .radius(0.),
            ),
        );
    let card = div()
        .flex()
        .flex_col()
        .min_h(px(96.))
        .rounded(px(RADIUS))
        .bg(p.c("surface-elevated"))
        .shadow(shadows)
        .child(editor)
        .child(controls);
    div().w_full().flex_none().pb_4().child(
        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX))
            .mx_auto()
            .px(px(pad))
            .child(card),
    )
}
