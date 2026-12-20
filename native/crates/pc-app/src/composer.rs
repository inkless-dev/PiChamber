//! Composer (`ChatInput.tsx`, desktop stacked layout): the elevated rounded box with the editor
//! on top and the controls row below. The editor grows with its text up to
//! `MAX_VISIBLE_COMPOSER_LINES` (5), then scrolls; Enter sends, Shift+Enter breaks the line.

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Sizable, Size};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    BoxShadow, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, point, px,
};

use crate::shell::Shell;
use pc_ui::tokens::chrome::{CHAT_COLUMN_MAX, chat_column_padding};
use pc_ui::{Icon, IconButton, Tone, Typo, TypoExt, Ui};

/// `chatInputRadius` on desktop.
const RADIUS: f32 = 24.0;
pub const PLACEHOLDER: &str = "Ask anything. @ files, / commands, ! shell, # snippets";
/// The placeholder when the composer is narrower than [`COMPACT_PLACEHOLDER_BELOW`].
pub const PLACEHOLDER_COMPACT: &str = "Ask anything. @ files, / commands";
/// `COMPACT_CHAT_PLACEHOLDER_MAX_WIDTH`.
pub const COMPACT_PLACEHOLDER_BELOW: f32 = 560.;

/// `isNarrowComposer`: the card was last laid out narrower than 560 px.
pub fn narrow(width: f32) -> bool {
    width > 0. && width < COMPACT_PLACEHOLDER_BELOW
}

/// Records the card's width each frame (React's `ResizeObserver`) and redraws when it
/// crosses the compact-placeholder width.
fn width_probe(cell: &std::rc::Rc<std::cell::Cell<f32>>) -> impl IntoElement {
    let cell = std::rc::Rc::clone(cell);
    gpui_kit::canvas(
        move |bounds, window, _| {
            let width = f32::from(bounds.size.width);
            if narrow(cell.replace(width)) != narrow(width) {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
/// `MAX_VISIBLE_COMPOSER_LINES` (desktop).
pub const MAX_LINES: usize = 5;

/// Point the component library's text colours at the palette (`composer/editor/theme.ts`):
/// text `surface-foreground`, placeholder `surface-muted-foreground`, caret
/// `surface-foreground`, selection `interactive-selection` at 55%.
pub fn sync_editor_theme(cx: &mut gpui_kit::App) {
    let p = pc_ui::Ui::get(cx).palette.clone();
    let theme = gpui_kit::component::Theme::global_mut(cx);
    theme.colors.foreground = p.c("surface-foreground");
    theme.colors.muted_foreground = p.c("surface-muted-foreground");
    theme.colors.caret = p.c("surface-foreground");
    theme.colors.selection = p.c("interactive-selection").opacity(0.55);
    // The Files editor: the panel's background throughout, line numbers muted.
    let style = &mut std::sync::Arc::make_mut(&mut theme.highlight_theme).style;
    style.editor_background = Some(p.c("background"));
    style.editor_gutter_background = Some(p.c("background"));
    style.editor_foreground = Some(p.c("foreground"));
    style.editor_active_line = Some(p.c("interactive-hover").opacity(0.35));
    style.editor_line_number = Some(p.c("muted-foreground").opacity(0.7));
    style.editor_active_line_number = Some(p.c("foreground"));
    // Chrome's 500 ms caret blink, stopping after 5 s idle so a quiet window draws nothing.
    theme.cursor_blink =
        gpui_kit::component::input::CursorBlink::blinking(std::time::Duration::from_millis(500))
            .with_idle_timeout(std::time::Duration::from_secs(5));
    gpui_kit::component::Theme::sync_base(cx);
    pc_ui::scrollbar::install(p.dark, cx);
}

/// The editor state: auto-growing, Enter submits.
pub fn editor_state(
    window: &mut gpui_kit::Window,
    cx: &mut Context<TextareaState>,
) -> TextareaState {
    TextareaState::new(window, cx)
        .auto_grow(1, MAX_LINES)
        .placeholder(PLACEHOLDER)
        .submit_on_enter(true)
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    viewport_width: f32,
    focused: bool,
    // `isComposerLocked`: the editor takes no input.
    locked: bool,
    mode: crate::input_mode::InputMode,
    editor_state: &Entity<TextareaState>,
    action: Action,
    // The model and thinking triggers (`model_controls::triggers`); `None` without a session.
    triggers: Option<gpui_kit::AnyElement>,
    // The open autocomplete picker, drawn above the card.
    popup: Option<gpui_kit::AnyElement>,
    // The follow-up queue, stacked above the card (`QueuedMessageChips`).
    dock: Option<gpui_kit::AnyElement>,
    // Below the card, in the same column (the draft's starter chips).
    below: Option<gpui_kit::AnyElement>,
    // The attachment cards, above the editor (`AttachedFilesList`).
    attachments: Option<gpui_kit::AnyElement>,
    // The + button's bounds, for its menu.
    attach_anchor: &std::rc::Rc<std::cell::Cell<gpui_kit::Bounds<gpui_kit::Pixels>>>,
    // The card's last laid-out width (the compact placeholder).
    card_width: &std::rc::Rc<std::cell::Cell<f32>>,
    cx: &Context<Shell>,
) -> impl IntoElement {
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
    let shell = mode.is_shell();
    if focused {
        // focus-within:ring-1 ring-primary/30; shell mode rings in `status-info` at 45%.
        shadows.push(BoxShadow {
            color: if shell {
                p.c("status-info").opacity(0.45)
            } else {
                p.c("primary/30")
            },
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        });
    }
    // `min-h-[52px] px-3 pt-3 pb-2`, `typography-ui-label` (14 px / 20 px). The textarea pads
    // itself 8 px across and 2 px down at this size, so the wrapper keeps the difference.
    // Under attachment cards the editor's top padding is `pt-1.5`.
    let top = if attachments.is_some() { 6. } else { 12. };
    let editor = div()
        .flex_1()
        .min_h(px(52.))
        .when(shell, |d| d.font_family(ui.fonts.mono.clone()))
        .pt(px(top - 2.))
        .px(px(12. - 8.))
        .pb(px(8. - 2.))
        .child(
            Textarea::new(editor_state)
                .on_paste({
                    let shell = cx.entity().downgrade();
                    move |item, window, cx| {
                        shell
                            .update(cx, |this, cx| this.on_paste(item, window, cx))
                            .unwrap_or(false)
                    }
                })
                .disabled(locked)
                .appearance(false)
                .bordered(false)
                .with_size(Size::Size(px(16.))),
        );
    // A shell command runs without the model, so its picker and the toggles step aside.
    let model = (!shell).then(|| {
        triggers.unwrap_or_else(|| {
            div()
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
                )
                .into_any_element()
        })
    });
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
                    div()
                        .relative()
                        .flex_none()
                        .child(crate::model_controls::anchor_probe(attach_anchor))
                        .child(
                            IconButton::new("attach", "add-circle")
                                .size(24.)
                                .icon_size(18.)
                                .tone(Tone::Foreground)
                                .radius(0.)
                                .on_click({
                                    let this = cx.entity().downgrade();
                                    move |_, _, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            this.attachments.menu_open =
                                                !this.attachments.menu_open;
                                            cx.notify();
                                        });
                                    }
                                }),
                        ),
                )
                .children(model),
        )
        .child(action_buttons(action, cx));
    let card = div()
        .relative()
        .flex()
        .flex_col()
        .min_h(px(96.))
        .rounded(px(RADIUS))
        .bg(p.c("surface-elevated"))
        .shadow(shadows)
        .child(width_probe(card_width))
        .when(shell, |d| d.child(shell_banner(mode, cx)))
        .children(attachments)
        .child(editor)
        .child(controls)
        .children(popup)
        // `useComposerDrop`: files dragged in from the system show the overlay; a drop adds
        // them (shell mode takes none).
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .invisible()
                .group_drag_over::<gpui_kit::ExternalPaths>("composer-card", |s| s.visible())
                .child(crate::attachments_ui::drop_overlay(RADIUS, cx)),
        )
        .group("composer-card")
        .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
            if !this.input_mode().is_shell() {
                this.attach_paths(paths.paths().to_vec(), cx);
            }
        }));
    div().w_full().flex_none().pb_4().child(
        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX))
            .mx_auto()
            .px(px(pad))
            .children(dock)
            .child(card)
            .children(below),
    )
}

/// The shell-mode line above the editor (`chat-input-shell-mode`).
fn shell_banner(mode: crate::input_mode::InputMode, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let fg = p.c("foreground");
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_3()
        .pt_2()
        .typo(Typo::Micro)
        .text_color(p.c("muted-foreground"))
        .child(
            div()
                .flex_none()
                .child(Icon::new("terminal-box").size(14.).color(fg)),
        )
        .child(
            div()
                .flex_none()
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(fg)
                .child("Shell"),
        )
        .child(div().min_w_0().truncate().child(mode.context_note()))
        .child(div().ml_auto().flex_none().child("Esc to exit"))
}

/// What the composer's primary control can do (`ComposerActionButtons` props).
#[derive(Debug, Clone, Copy, Default)]
pub struct Action {
    /// A session is open and the draft has text.
    pub can_send: bool,
    /// `canAbort`: an agent turn is running.
    pub can_abort: bool,
    /// Shell mode: the send button reads Run.
    pub shell: bool,
}

/// `ComposerActionButtons`: idle sends; a running turn shows Stop, plus the follow-up
/// button above it while the draft has text. Buttons are `size-6`.
fn action_buttons(action: Action, cx: &Context<Shell>) -> gpui_kit::AnyElement {
    let p = &Ui::get(cx).palette;
    let button = |id: &'static str| {
        div()
            .id(id)
            .size(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
    };
    if !action.can_abort && action.shell {
        // A shell command runs rather than sends, and the button says so.
        let ready = action.can_send;
        let (bg, hover) = (p.c("primary-base"), p.c("primary-hover"));
        let fg = if ready {
            p.c("primary-foreground")
        } else {
            p.c("foreground")
        };
        return div()
            .id("send")
            .h(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px(px(10.))
            .rounded_full()
            .typo(Typo::UiLabel)
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(fg)
            .when(ready, |d| {
                d.bg(bg)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
            })
            .when(!ready, |d| d.opacity(0.3))
            .child(Icon::new("play").size(14.).color(fg))
            .child("Run")
            .into_any_element();
    }
    if !action.can_abort {
        // Ready to send, it fills like the other finishing actions; otherwise a faint glyph.
        let ready = action.can_send;
        let (bg, hover) = (p.c("primary-base"), p.c("primary-hover"));
        return button("send")
            .when(ready, |d| {
                d.rounded_full()
                    .bg(bg)
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .child(
                        Icon::new("send-plane-2")
                            .size(14.)
                            .color(p.c("primary-foreground")),
                    )
            })
            .when(!ready, |d| {
                d.opacity(0.3)
                    .child(Icon::new("send-plane-2").size(16.).color(p.c("foreground")))
            })
            .into_any_element();
    }
    let error = p.c("status-error");
    div()
        .relative()
        .when(action.can_send, |d| {
            // `absolute bottom-full left-1/2 -translate-x-1/2 mb-1`
            d.child(
                button("follow-up")
                    .absolute()
                    .bottom(px(28.))
                    .left_0()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.queue_follow_up(window, cx)))
                    .child(
                        Icon::new("send-plane-2")
                            .size(16.)
                            .rotate(-90.)
                            .color(p.c("primary")),
                    ),
            )
        })
        .child(
            button("stop")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.abort(cx)))
                .child(Icon::new("stop-duotone").size(20.).color(error)),
        )
        .into_any_element()
}
