//! `QueuedMessageChips`: the follow-up queue above the composer card.
//!
//! Not yet here: drag to reorder (the handle is drawn), the SDK's "N steering messages
//! waiting" lines, and the `max-h-[10.5rem]` scroll.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use pc_ui::{Icon, Palette, Typo, TypoExt, Ui};

use crate::message_queue::{ChipState, ChipView};
use crate::shell::Shell;

pub struct View {
    pub chips: Vec<ChipView>,
    /// `Sends after <command>` replaces the clock while an extension command runs.
    pub running_command: Option<String>,
}

/// `pb-2 px-1`, then the `rounded-xl border border-border/60 bg-surface-elevated shadow-sm`
/// panel: a `px-3 py-2` header and the chips at `px-3 pb-3 gap-1.5`.
pub fn render(view: &View, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let header = div()
        .flex()
        .w_full()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .child(
            div()
                .flex_none()
                .typo(Typo::UiLabel)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(p.c("foreground"))
                .child(format!("Follow-up messages {}", view.chips.len())),
        )
        .child(match &view.running_command {
            Some(command) => div()
                .ml_auto()
                .min_w_0()
                .truncate()
                .typo(Typo::Meta)
                .text_color(p.c("muted-foreground"))
                .child(format!("Sends after {command}"))
                .into_any_element(),
            None => div()
                .ml_auto()
                .child(Icon::new("time").size(16.).color(p.c("muted-foreground")))
                .into_any_element(),
        });
    let list = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px_3()
        .pb_3()
        .children(view.chips.iter().map(|chip| chip_row(chip, p, cx)));
    div()
        .w_full()
        .pb_2()
        .px_1()
        .child(
            div()
                .rounded(px(12.))
                .border_1()
                .border_color(p.c("border/60"))
                .bg(p.c("surface-elevated"))
                .text_color(p.c("surface-elevated-foreground"))
                .shadow_sm()
                .overflow_hidden()
                .child(header)
                .child(list),
        )
        .into_any_element()
}

/// One entry: drag handle, first line (`+N files`), Edit, Steer or Check status, Remove;
/// a status line under it when sending, checking, failed or uncertain.
fn chip_row(chip: &ChipView, p: &Palette, cx: &Context<Shell>) -> AnyElement {
    let muted = p.c("muted-foreground");
    let busy = matches!(chip.state, ChipState::Sending | ChipState::Checking);
    let id = chip.id.clone();
    let mut row = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(Icon::new("draggable").size(16.).color(muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .typo(Typo::UiLabel)
                .text_color(p.c("foreground"))
                .child(if chip.first_line.is_empty() {
                    "(empty)".to_string()
                } else {
                    chip.first_line.clone()
                })
                .when(chip.attachment_count > 0, |d| {
                    d.child(
                        div()
                            .ml_1()
                            .text_color(muted)
                            .child(if chip.attachment_count == 1 {
                                "+1 file".to_string()
                            } else {
                                format!("+{} files", chip.attachment_count)
                            }),
                    )
                }),
        )
        .child(
            small_button(&chip.id, "edit", "edit", "Edit", !chip.can_edit, p).when(
                chip.can_edit,
                |b| {
                    let id = id.clone();
                    b.on_click(
                        cx.listener(move |this, _, window, cx| this.queue_edit(&id, window, cx)),
                    )
                },
            ),
        );
    if chip.can_check {
        row = row.child(
            small_button(&chip.id, "check", "refresh", "Check status", busy, p).when(!busy, |b| {
                let id = id.clone();
                b.on_click(cx.listener(move |this, _, _, cx| this.queue_check(&id, cx)))
            }),
        );
    } else if chip.can_send_now {
        row = row.child(
            small_button(&chip.id, "steer", "send-plane", "Steer", busy, p).when(!busy, |b| {
                let id = id.clone();
                b.on_click(cx.listener(move |this, _, _, cx| this.queue_steer(&id, cx)))
            }),
        );
    }
    let hover = p.c("interactive-hover");
    row = row.child(
        div()
            .id(SharedString::from(format!("queue-remove-{}", chip.id)))
            .flex()
            .flex_none()
            .size(px(24.))
            .items_center()
            .justify_center()
            .rounded_full()
            .when(chip.can_remove, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.queue_remove(&id, cx)))
            })
            .when(!chip.can_remove, |d| d.opacity(0.5))
            .child(Icon::new("close").size(16.).color(muted)),
    );
    let status = chip.state.label().map(|label| {
        let color = match chip.state {
            ChipState::Failed => p.c("status-error"),
            ChipState::Uncertain => p.c("status-warning"),
            _ => muted,
        };
        div()
            .pl_6()
            .typo(Typo::Micro)
            .text_color(color)
            .child(label)
    });
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .py_1()
        .child(row)
        .children(status)
        .into_any_element()
}

/// `Button variant="secondary" size="xs"` with its icon: `h-6 px-1.5 gap-1
/// rounded-[7px] bg-interactive-hover`, `typography-meta font-medium`; disabled at 50%.
fn small_button(
    entry: &str,
    which: &str,
    icon: &'static str,
    label: &'static str,
    disabled: bool,
    p: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let active = p.c("interactive-active");
    div()
        .id(SharedString::from(format!("queue-{which}-{entry}")))
        .flex()
        .flex_none()
        .h(px(24.))
        .px(px(6.))
        .gap_1()
        .items_center()
        .rounded(px(7.))
        .bg(p.c("interactive-hover"))
        .text_color(p.c("foreground"))
        .typo(Typo::Meta)
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer().hover(move |s| s.bg(active))
        })
        // `h-3 w-3` loses to the button's `[&_svg:not([class*=size-])]:size-4`: 16 px.
        .child(Icon::new(icon).size(16.).color(p.c("foreground")))
        .child(label)
}
