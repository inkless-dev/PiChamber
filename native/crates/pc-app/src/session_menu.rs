//! A session row's actions (`SessionNodeContextMenu.tsx`): the right-click menu, inline
//! rename (`SessionNodeItem`'s rename form) and their calls through `Live`.
//!
//! Delete asks first (`SessionDeleteConfirmDialog`) unless "Never ask" was ticked; that
//! choice lives in memory until settings are persisted (React keeps it in `useUIStore`).
//!
//! Not yet here: Pin, Snooze, Export Markdown, Open in Mini Chat window.

use gpui_kit::AnimationExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Window, div, px,
};
use pc_ui::{Icon, Typo, TypoExt, Ui};

use crate::shell::Shell;

/// The open row menu's session (it opens at `Controls::menu_at`).
#[derive(Clone)]
pub struct RowMenu {
    pub session: String,
}

/// A row being renamed in place.
pub struct Renaming {
    pub session: String,
    pub input: Entity<InputState>,
}

#[derive(Clone, Copy)]
enum Item {
    Rename,
    CopyId,
    Archive,
    Delete,
}

/// The delete confirmation on screen: the session and the title it names.
pub struct DeleteConfirm {
    pub session: String,
    pub title: String,
}

/// The menu (`min-w-[180px]`, glass surface, `p-1`; items `px-2 py-1 gap-2 rounded-lg`, icons
/// `size-4` muted, Delete in `destructive`, a rule before Archive).
pub fn render(menu: &RowMenu, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let hover = p.c("interactive-hover");
    let item = |which: Item, icon: &'static str, label: &'static str| {
        let destructive = matches!(which, Item::Delete);
        let (fg, icon_fg) = if destructive {
            (p.c("destructive"), p.c("destructive"))
        } else {
            (p.c("foreground"), p.c("muted-foreground"))
        };
        let session = menu.session.clone();
        div()
            .id(label)
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(8.))
            .cursor_pointer()
            .typo(Typo::UiLabel)
            .text_color(fg)
            .hover(move |s| s.bg(hover))
            .child(div().mr_1().child(Icon::new(icon).size(14.).color(icon_fg)))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_controls(window, cx);
                match which {
                    Item::Rename => this.start_rename(&session, window, cx),
                    Item::CopyId => {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(session.clone()));
                    }
                    Item::Archive => this.archive_session(&session, cx),
                    Item::Delete => this.request_delete(&session, cx),
                }
            }))
    };
    pc_ui::popover::surface(p, None)
        .id("row-menu")
        .min_w(px(180.))
        .p_1()
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(item(Item::Rename, "pencil-ai", "Rename"))
        .child(item(Item::CopyId, "file-copy", "Copy session ID"))
        .child(div().mx(px(-4.)).my(px(2.)).h(px(1.)).bg(p.c("border")))
        .child(item(Item::Archive, "inbox-archive", "Archive"))
        .child(item(Item::Delete, "delete-bin", "Delete"))
        .into_any_element()
}

/// The rename form in place of the row's title: the field, Save (check) and Cancel (close).
pub fn rename_form(renaming: &Renaming, cx: &Context<Shell>) -> impl IntoElement + use<> {
    let p = &Ui::get(cx).palette;
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    let button = |id: &'static str, icon: &'static str| {
        div()
            .id(id)
            .flex_none()
            .cursor_pointer()
            .child(
                Icon::new(icon)
                    .size(16.)
                    .color(muted)
                    .group_hover_color(id, fg),
            )
            .group(id)
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h(px(32.))
        .items_center()
        .gap_2()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(
            div().flex_1().min_w_0().typo(Typo::UiLabel).child(
                Input::new(&renaming.input)
                    .appearance(false)
                    .bordered(false),
            ),
        )
        .child(
            button("rename-save", "check")
                .on_click(cx.listener(|this, _, window, cx| this.finish_rename(true, window, cx))),
        )
        .child(
            button("rename-cancel", "close")
                .on_click(cx.listener(|this, _, window, cx| this.finish_rename(false, window, cx))),
        )
}

impl Shell {
    /// Right-click on a row: open its menu at the pointer.
    pub fn open_row_menu(&mut self, session: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.row_menu = Some(RowMenu { session });
        self.controls.menu_at = at;
        self.controls.open = crate::model_controls::Open::RowMenu;
        cx.notify();
    }

    /// "Rename": the row turns into a field holding the current title, focused.
    pub fn start_rename(&mut self, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = self
            .model
            .session(session)
            .map(|r| r.title.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Rename");
            state.set_value(title, window, cx);
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.finish_rename(true, window, cx);
            }
        })
        .detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        self.renaming = Some(Renaming {
            session: session.to_string(),
            input,
        });
        cx.notify();
    }

    /// Save (`handleSaveEdit`) or cancel (`handleCancelEdit`) the rename in progress.
    pub fn finish_rename(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if save {
            let title = renaming.input.read(cx).value().to_string();
            if let Some(live) = self.live.as_mut() {
                live.rename_session(&renaming.session, &title);
                self.model = live.shell_model(&self.model);
            }
        }
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Archive the row now; it comes back if the server refuses.
    pub fn archive_session(&mut self, session: &str, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            live.archive_session(session, true);
            self.model = live.shell_model(&self.model);
        }
        cx.notify();
    }

    /// Delete: the row hides now and is tombstoned when the server confirms.
    pub fn delete_session(&mut self, session: &str, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            live.delete_session(session);
            self.model = live.shell_model(&self.model);
        }
        cx.notify();
    }

    /// Delete from the menu: ask first, unless "Never ask" is on.
    pub fn request_delete(&mut self, session: &str, cx: &mut Context<Self>) {
        if !self.ask_before_delete {
            self.delete_session(session, cx);
            return;
        }
        let title = self
            .model
            .session(session)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| "Untitled Session".into());
        self.delete_confirm = Some(DeleteConfirm {
            session: session.to_string(),
            title,
        });
        cx.notify();
    }

    /// Close the confirmation, deleting when `confirm`.
    pub fn finish_delete(&mut self, confirm: bool, cx: &mut Context<Self>) {
        if let Some(d) = self.delete_confirm.take()
            && confirm
        {
            self.delete_session(&d.session, cx);
        }
        cx.notify();
    }

    /// Escape while renaming cancels it.
    pub fn rename_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.delete_confirm.is_some() && key == "escape" {
            self.finish_delete(false, cx);
            return true;
        }
        if self.renaming.is_some() && key == "escape" {
            self.finish_rename(false, window, cx);
            return true;
        }
        false
    }
}

/// `SessionDeleteConfirmDialog`: a `max-w-sm` card (`p-6 gap-5 rounded-xl border`) on the
/// `bg-black/40` backdrop (`/25` light), centred. A press on the backdrop cancels.
pub fn delete_dialog(confirm: &DeleteConfirm, ask: bool, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
    let hover = p.c("interactive-hover/50");
    let destructive = p.c("destructive");
    let destructive_hover = p.c("destructive/90");
    let never_ask = div()
        .id("never-ask")
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .typo(Typo::UiLabel)
        .text_color(p.c("muted-foreground"))
        .hover({
            let fg = p.c("foreground");
            move |s| s.text_color(fg)
        })
        .child(if ask {
            Icon::new("checkbox-blank")
                .size(16.)
                .color(p.c("muted-foreground"))
        } else {
            Icon::new("checkbox").size(16.).color(p.c("primary"))
        })
        .child("Never ask")
        .on_click(cx.listener(|this, _, _, cx| {
            this.ask_before_delete = !this.ask_before_delete;
            let width = Some(this.sidebar.width);
            this.persist.save_prefs(this.ask_before_delete, width);
            cx.notify();
        }));
    let button = |id: &'static str| {
        div()
            .id(id)
            .h(px(32.))
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .cursor_pointer()
            .typo(Typo::UiLabel)
    };
    let card = div()
        .id("delete-dialog")
        .w_full()
        .max_w(px(384.))
        .flex()
        .flex_col()
        .gap_5()
        .p_6()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border"))
        .bg(p.c("background"))
        .text_color(p.c("foreground"))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(14.))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child("Delete session?"),
                )
                .child(
                    div()
                        .typo(Typo::UiLabel)
                        .text_color(p.c("muted-foreground"))
                        .child(format!(
                            "\"{}\" will be permanently deleted.",
                            confirm.title
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(never_ask)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            button("delete-cancel")
                                .border_1()
                                .border_color(p.c("border"))
                                .text_color(p.c("foreground"))
                                .hover(move |s| s.bg(hover))
                                .child("Cancel")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.finish_delete(false, cx)),
                                ),
                        )
                        .child(
                            button("delete-confirm")
                                .bg(destructive)
                                // React's `text-destructive-foreground` resolves to nothing; the label inherits.
                                .text_color(p.c("foreground"))
                                .hover(move |s| s.bg(destructive_hover))
                                .child("Delete")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.finish_delete(true, cx)),
                                ),
                        ),
                ),
        );
    div()
        .id("delete-backdrop")
        .absolute()
        .inset_0()
        .bg(backdrop)
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .occlude()
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.finish_delete(false, cx);
            }),
        )
        .child(card)
        .with_animation(
            "delete-dialog-enter",
            gpui_kit::Animation::new(pc_ui::popover::ENTER)
                .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
            |d, t| d.opacity(t),
        )
        .into_any_element()
}
