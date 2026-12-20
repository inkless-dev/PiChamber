//! `BackgroundTasksMenu`: the header's Background tasks button and its menu of New worktree
//! tasks (building, ready, failed with Restore draft). Hovering the button opens the menu;
//! leaving both closes it after 150 ms. The button shows only while there are tasks.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, px,
};
use pc_ui::{Button, ButtonSize, ButtonVariant, Icon, IconButton, Typo, TypoExt, Ui, WorkingMark};

use crate::shell::Shell;
use crate::worktree_tasks::{Entry, Tasks};

/// The menu's open state and the trigger's bounds.
#[derive(Default)]
pub struct TasksUi {
    pub open: bool,
    pub anchor: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer is over the button / the menu. Their enter and leave events can arrive in
    /// either order, so each is tracked and the menu closes only when both are left.
    trigger_hovered: bool,
    menu_hovered: bool,
}

/// `isWorktreePromptPending`: ready, its prompt not yet sent.
fn prompt_pending(e: &Entry) -> bool {
    e.receipt.is_some() && e.failed_send.is_some() && e.state.is_none()
}

/// `isWorktreeTaskCompleted`: ready and nothing left to send.
fn completed(e: &Entry) -> bool {
    e.receipt.is_some() && e.state.is_none() && e.failed_send.is_none()
}

/// One task row's view.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    pub title: String,
    pub detail: String,
    pub kind: RowKind,
    /// A failed task kept its prompt (Restore draft).
    pub restorable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Working,
    Failed,
    Completed,
}

/// The menu's rows, newest first, and how many are still working.
pub fn rows(tasks: &Tasks) -> (Vec<Row>, usize) {
    let mut entries: Vec<&Entry> = tasks.entries().collect();
    entries.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(a.key.cmp(&b.key)));
    let mut active = 0;
    let rows = entries
        .into_iter()
        .map(|e| {
            let failed = e.state.as_ref().is_some_and(|s| s.is_failed());
            let working = e.state.is_some() && !failed;
            let pending = prompt_pending(e);
            if working || pending {
                active += 1;
            }
            let title = if failed {
                e.state
                    .as_ref()
                    .map_or("Worktree creation failed".into(), |s| s.label.clone())
            } else if working {
                e.state
                    .as_ref()
                    .map_or("Creating worktree...".into(), |s| s.label.clone())
            } else if pending {
                "Sending prompt...".into()
            } else {
                let branch = e
                    .branch
                    .clone()
                    .or_else(|| e.receipt.as_ref().map(|r| r.branch.clone()))
                    .unwrap_or_else(|| "new worktree".into());
                format!("Worktree ready: {branch}")
            };
            let detail = if failed {
                e.state
                    .as_ref()
                    .and_then(|s| s.error.clone())
                    .unwrap_or_default()
            } else {
                e.path
                    .clone()
                    .unwrap_or_else(|| e.intent.source_directory.clone())
            };
            Row {
                key: e.key.clone(),
                title,
                detail,
                kind: if failed {
                    RowKind::Failed
                } else if completed(e) {
                    RowKind::Completed
                } else {
                    RowKind::Working
                },
                restorable: failed && e.failed_send.is_some(),
            }
        })
        .collect();
    (rows, active)
}

/// `DESKTOP_HEADER_ICON_BUTTON_CLASS` with `w-auto px-2.5`: the working mark (or the task
/// icon when nothing is working) and "Background tasks".
pub fn trigger(active: bool, ui: &TasksUi, cx: &Context<Shell>) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let fg = p.c("foreground");
    let hover = p.c("interactive-hover");
    div()
        .id("background-tasks")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(32.))
        .px(px(10.))
        .rounded(px(pc_ui::tokens::radius::MD))
        .typo(Typo::UiLabel)
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(if active {
            WorkingMark::new(fg).small().into_any_element()
        } else {
            Icon::new("task").size(18.).color(fg).into_any_element()
        })
        .child("Background tasks")
        .child(crate::model_controls::anchor_probe(&ui.anchor))
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.hover_tasks(false, *hovered, cx)))
        .on_click(cx.listener(|this, _, _, cx| {
            this.tasks_ui.open = !this.tasks_ui.open;
            cx.notify();
        }))
        .into_any_element()
}

/// The menu (`DropdownMenuContent align="end"`, `w-[min(26rem,calc(100vw-2rem))]
/// max-h-[70vh] overflow-y-auto p-0`) 4 px under the button, its right edge on the button's.
pub fn menu(
    rows: Vec<Row>,
    active: usize,
    ui: &TasksUi,
    viewport_height: f32,
    cx: &Context<Shell>,
) -> AnyElement {
    use gpui_kit::{MouseButton, anchored, deferred, point};
    let p = Ui::get(cx).palette.clone();
    let muted = p.c("muted-foreground");
    let header = div()
        .border_b_1()
        .border_color(p.c("border"))
        .px_3()
        .py(px(10.))
        .child(
            div()
                .typo(Typo::UiLabel)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(p.c("foreground"))
                .child("Background tasks"),
        )
        .child(
            div()
                .typo(Typo::Micro)
                .text_color(muted)
                .child(if active == 1 {
                    "1 worktree is being created".to_string()
                } else {
                    format!("{active} worktrees are being created")
                }),
        );
    let list = rows.into_iter().enumerate().map(|(i, row)| {
        let icon = match row.kind {
            RowKind::Working => WorkingMark::new(p.c("foreground"))
                .small()
                .box_size(16.)
                .into_any_element(),
            RowKind::Failed => Icon::new("alert")
                .size(16.)
                .color(p.c("status-error"))
                .into_any_element(),
            RowKind::Completed => Icon::new("git-branch")
                .size(16.)
                .color(p.c("status-success"))
                .into_any_element(),
        };
        let key = row.key.clone();
        let actions =
            match row.kind {
                RowKind::Failed => Some(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .when(row.restorable, |d| {
                            let key = key.clone();
                            d.child(
                                Button::new(("task-restore", i), "Restore draft")
                                    .size(ButtonSize::Xs)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.restore_worktree_task(&key, window, cx)
                                    })),
                            )
                        })
                        .child({
                            let key = key.clone();
                            Button::new(("task-dismiss", i), "Dismiss")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Xs)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_worktree_task(&key, false, cx)
                                }))
                        }),
                ),
                RowKind::Completed => Some(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child({
                            let key = key.clone();
                            Button::new(("task-open", i), "Open")
                                .size(ButtonSize::Xs)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_worktree_task(&key, cx)
                                }))
                        })
                        .child({
                            let key = key.clone();
                            IconButton::new(("task-clear", i), "close")
                                .size(24.)
                                .icon_size(14.)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_worktree_task(&key, true, cx)
                                }))
                        }),
                ),
                RowKind::Working => None,
            };
        div()
            .flex()
            .items_start()
            .gap_3()
            .px_3()
            .py_3()
            .when(i > 0, |d| d.border_t_1().border_color(p.c("border")))
            .child(div().mt(px(2.)).flex_none().child(icon))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::UiLabel)
                            .text_color(p.c("foreground"))
                            .child(row.title),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .truncate()
                            .typo(Typo::Micro)
                            .text_color(muted)
                            .child(row.detail),
                    ),
            )
            .children(actions)
    });
    let surface = pc_ui::popover::surface(&p, None)
        .id("background-tasks-menu")
        .w(px(416.))
        .max_h(px(0.7 * viewport_height))
        .overflow_y_scroll()
        .occlude()
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.hover_tasks(true, *hovered, cx)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .children(list);
    let b = ui.anchor.get();
    deferred(
        anchored()
            .position(point(b.right(), (b.bottom() + px(4.)).round()))
            .anchor(gpui_kit::Anchor::TopRight)
            .snap_to_window_with_margin(px(8.))
            .child(pc_ui::popover::appear("tasks-popup", surface)),
    )
    .with_priority(2)
    .into_any_element()
}

impl Shell {
    /// Hovering the button or the menu keeps it open; leaving closes it after 150 ms.
    pub fn hover_tasks(&mut self, menu: bool, hovered: bool, cx: &mut Context<Self>) {
        let ui = &mut self.tasks_ui;
        if menu {
            ui.menu_hovered = hovered;
        } else {
            ui.trigger_hovered = hovered;
        }
        if hovered {
            if !ui.open {
                ui.open = true;
                cx.notify();
            }
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                let ui = &mut this.tasks_ui;
                if ui.open && !ui.trigger_hovered && !ui.menu_hovered {
                    ui.open = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn close_tasks_menu(&mut self) {
        let ui = &mut self.tasks_ui;
        ui.open = false;
        ui.menu_hovered = false;
        ui.trigger_hovered = false;
    }

    /// Dismiss (a failed task) or the close button (a completed one).
    pub fn dismiss_worktree_task(&mut self, key: &str, completed: bool, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            let mut tasks = live.tasks();
            if completed {
                tasks.clear_entry(key);
            } else {
                tasks.dismiss_failed(key);
            }
        }
        cx.notify();
    }

    /// Open (a completed task): a draft in the new worktree.
    pub fn open_worktree_task(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let path = {
            let mut tasks = live.tasks();
            let Some(path) = tasks
                .get_entry_by_key(key)
                .filter(|e| completed(e))
                .and_then(|e| e.receipt.as_ref().map(|r| r.path.clone()))
            else {
                return;
            };
            tasks.clear_entry(key);
            path
        };
        self.close_tasks_menu();
        self.open_draft_in(&path, cx);
    }

    /// Restore draft (`restoreWorktreeFailedSend`): the failed prompt goes back into a draft
    /// in its source folder, unless that draft already holds other text.
    pub fn restore_worktree_task(
        &mut self,
        key: &str,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let Some((directory, failed)) = live
            .tasks()
            .get_entry_by_key(key)
            .and_then(|e| Some((e.intent.source_directory.clone(), e.failed_send.clone()?)))
        else {
            return;
        };
        let current = self.composer.read(cx).value().trim().to_string();
        let same_draft = self
            .draft
            .as_ref()
            .is_some_and(|d| d.directory.trim_end_matches('/') == directory.trim_end_matches('/'));
        if same_draft && !current.is_empty() && current != failed.prompt {
            self.toast(
                crate::toast::ToastKind::Error,
                "Draft already has content",
                Some("Your failed prompt was kept in Background tasks."),
                cx,
            );
            return;
        }
        if let Some(live) = self.live.as_mut() {
            live.tasks().consume_failed_send(key, &failed);
        }
        self.close_tasks_menu();
        self.open_draft_in(&directory, cx);
        let cursor = failed.prompt.len();
        self.set_composer(
            &crate::composer_data::Edit {
                text: failed.prompt,
                cursor,
            },
            window,
            cx,
        );
    }
}
