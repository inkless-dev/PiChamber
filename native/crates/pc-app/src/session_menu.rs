//! A session row's actions (`SessionNodeContextMenu.tsx`): the right-click menu, inline
//! rename (`SessionNodeItem`'s rename form) and their calls through `Live`.
//!
//! Not yet here: Pin, Snooze, Export Markdown, Open in Mini Chat window, and Delete
//! (held back until its confirmation dialog exists).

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
    /// Not offered until the confirmation dialog exists (see the module doc).
    #[allow(dead_code)]
    Delete,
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
                    Item::Delete => this.delete_session(&session, cx),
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
        // Delete stays out until its confirmation dialog exists: it is permanent.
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

    /// Escape while renaming cancels it.
    pub fn rename_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() && key == "escape" {
            self.finish_rename(false, window, cx);
            return true;
        }
        false
    }
}
