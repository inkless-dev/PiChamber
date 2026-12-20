//! The Files tree's operations (`useFileOperations`, `SidebarFileRow`'s menu): the row menu
//! (its ⋯ button or a right-click), the toolbar's New menu, and the Create file / Create folder /
//! Rename / Delete dialog. Like React, a rename or delete closes the tabs under the old path.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnimationExt as _, AnyElement, AppContext as _, Context, Entity, Focusable as _,
    InteractiveElement, IntoElement, ParentElement, Pixels, Point, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use pc_files::{FilesApi as _, WriteError, WriteOptions};
use pc_ui::{Icon, Typo, TypoExt as _, Ui};

use crate::shell::Shell;

/// What a menu acts on: a row, or (None) the folder root from the toolbar's New button.
#[derive(Clone, Debug)]
pub struct MenuTarget {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct FilesMenu {
    pub target: Option<MenuTarget>,
    /// Where it opens, and whether it hangs from its top-right corner (a button) or top-left
    /// (the pointer).
    pub at: Point<Pixels>,
    pub from_right: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    CreateFile,
    CreateFolder,
    Rename,
    Delete,
}

pub struct FilesDialog {
    pub op: Operation,
    /// The folder to create in, or the item to rename or delete.
    pub path: String,
    pub name: String,
    pub input: Option<Entity<InputState>>,
    pub busy: bool,
}

fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => path[..i].to_owned(),
        None => String::new(),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

impl Shell {
    pub(crate) fn files_open_menu(&mut self, mut menu: FilesMenu, cx: &mut Context<Self>) {
        // A button's menu hangs below it (`side="bottom"`): the click is at its centre.
        if menu.from_right {
            menu.at.y += px(18.);
            menu.at.x += px(12.);
        }
        self.files_menu = Some(menu);
        cx.notify();
    }

    fn files_close_menu(&mut self, cx: &mut Context<Self>) {
        if self.files_menu.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn files_open_dialog(
        &mut self,
        op: Operation,
        path: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files_menu = None;
        let input = (op != Operation::Delete).then(|| {
            let placeholder = if op == Operation::Rename {
                "New name"
            } else {
                "Name"
            };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            if op == Operation::Rename {
                let value = name.clone();
                input.update(cx, |i, cx| i.set_value(value, window, cx));
            }
            cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| match e {
                InputEvent::PressEnter { .. } => this.files_submit_dialog(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
            input.read(cx).focus_handle(cx).focus(window, cx);
            input
        });
        self.files_dialog = Some(FilesDialog {
            op,
            path,
            name,
            input,
            busy: false,
        });
        cx.notify();
    }

    pub(crate) fn files_close_dialog(&mut self, cx: &mut Context<Self>) {
        if self.files_dialog.take().is_some() {
            cx.notify();
        }
    }

    /// `useFileOperations.submit`.
    fn files_submit_dialog(&mut self, cx: &mut Context<Self>) {
        use crate::toast::ToastKind;
        let (Some(live), Some(root)) = (self.live.as_ref(), self.files_panel.folder.clone()) else {
            return;
        };
        let Some(d) = self.files_dialog.as_mut() else {
            return;
        };
        if d.busy {
            return;
        }
        let name = d
            .input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        let required = match d.op {
            Operation::CreateFile => Some("Filename is required"),
            Operation::CreateFolder => Some("Folder name is required"),
            Operation::Rename => Some("Name is required"),
            Operation::Delete => None,
        };
        if let Some(message) = required.filter(|_| name.is_empty()) {
            self.toast(ToastKind::Error, message, None, cx);
            return;
        }
        d.busy = true;
        let (op, path) = (d.op, d.path.clone());
        let http = live.http().clone();
        // The folder to list again, and the path whose tabs close.
        let refresh = match op {
            Operation::CreateFile | Operation::CreateFolder => path.clone(),
            Operation::Rename | Operation::Delete => parent_of(&path),
        };
        let target = path.clone();
        let task = cx.background_spawn(async move {
            let path = target;
            match op {
                Operation::CreateFile => {
                    let options = WriteOptions {
                        expected_revision: Some(None),
                        overwrite: false,
                    };
                    match http.fs_write(&root, &join(&path, &name), "", &options) {
                        Ok(_) => Ok("File created"),
                        Err(WriteError::Conflict(_)) => Err("File already exists".to_owned()),
                        Err(_) => Err("Operation failed".to_owned()),
                    }
                }
                Operation::CreateFolder => http
                    .fs_mkdir(&root, &join(&path, &name))
                    .map(|_| "Folder created")
                    .map_err(|_| "Operation failed".to_owned()),
                Operation::Rename => http
                    .fs_rename(&root, &path, &join(&parent_of(&path), &name))
                    .map(|_| "Renamed successfully")
                    .map_err(|_| "Operation failed".to_owned()),
                Operation::Delete => http
                    .fs_delete(&root, &path)
                    .map(|_| "Deleted successfully")
                    .map_err(|_| "Operation failed".to_owned()),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.files_dialog.as_mut() {
                    d.busy = false;
                }
                match result {
                    Ok(message) => {
                        this.toast(ToastKind::Success, message, None, cx);
                        this.files_dialog = None;
                        if matches!(op, Operation::Rename | Operation::Delete) {
                            this.files_drop_tabs_under(&path, cx);
                        }
                        this.files_refresh_dir(refresh, cx);
                        let folder = this.files_panel.folder.clone();
                        if let (Some(live), Some(folder)) = (this.live.as_mut(), folder) {
                            live.ensure_git_status(&folder, true);
                        }
                    }
                    Err(message) => this.toast(ToastKind::Error, &message, None, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `removeOpenPathsByPrefix` and the editors behind them.
    fn files_drop_tabs_under(&mut self, prefix: &str, cx: &mut Context<Self>) {
        let Some(root) = self.files_panel.folder.clone() else {
            return;
        };
        let under = |p: &str| p == prefix || p.starts_with(&format!("{prefix}/"));
        self.open_files.retain(|p, _| !under(p));
        self.files_tabs.remove_open_paths_by_prefix(&root, prefix);
        self.files_tabs
            .remove_expanded_paths_by_prefix(&root, prefix);
        if self.files_panel.selected.as_deref().is_some_and(under) {
            self.files_tabs.set_selected_path(&root, None, true);
        }
        self.files_tabs.ensure_selected_path(&root);
        self.files_panel.selected = self.files_tabs.selected_path(&root).map(str::to_owned);
        self.save_files();
        cx.notify();
    }

    fn files_reveal(&mut self, path: String, cx: &mut Context<Self>) {
        let (Some(live), Some(root)) = (self.live.as_ref(), self.files_panel.folder.clone()) else {
            return;
        };
        let http = live.http().clone();
        let task = cx.background_spawn(async move { http.fs_reveal(&root, &path).is_ok() });
        cx.spawn(async move |this, cx| {
            if !task.await {
                let _ = this.update(cx, |this, cx| {
                    this.toast(
                        crate::toast::ToastKind::Error,
                        "Failed to reveal path",
                        None,
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// The open menu, over everything (like the Git menus).
    pub(crate) fn files_menu_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.files_menu.clone()?;
        let p = Ui::get(cx).palette.clone();
        let hover = p.c("interactive-hover");
        let root = self.files_panel.folder.clone().unwrap_or_default();
        let item =
            |id: &'static str, icon: &'static str, label: &'static str, destructive: bool| {
                let (fg, icon_fg) = if destructive {
                    (p.c("destructive"), p.c("destructive"))
                } else {
                    (p.c("foreground"), p.c("muted-foreground"))
                };
                div()
                    .id(id)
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
                    .child(Icon::new(icon).size(16.).color(icon_fg))
                    .child(label)
            };
        let rule = || div().mx(px(-4.)).my(px(2.)).h(px(1.)).bg(p.c("border"));
        let mut list = pc_ui::popover::surface(&p, None)
            .min_w(px(180.))
            .p_1()
            .flex()
            .flex_col();
        let create_in = |dir: String| {
            let (a, b) = (dir.clone(), dir);
            (
                cx.listener(
                    move |this: &mut Shell,
                          _: &gpui_kit::ClickEvent,
                          window: &mut Window,
                          cx: &mut Context<Shell>| {
                        this.files_open_dialog(
                            Operation::CreateFile,
                            a.clone(),
                            String::new(),
                            window,
                            cx,
                        )
                    },
                ),
                cx.listener(
                    move |this: &mut Shell,
                          _: &gpui_kit::ClickEvent,
                          window: &mut Window,
                          cx: &mut Context<Shell>| {
                        this.files_open_dialog(
                            Operation::CreateFolder,
                            b.clone(),
                            String::new(),
                            window,
                            cx,
                        )
                    },
                ),
            )
        };
        match &menu.target {
            None => {
                let (file, folder) = create_in(root.clone());
                list = list
                    .child(item("files-new-file", "file-add", "New file", false).on_click(file))
                    .child(
                        item("files-new-folder", "folder-add", "New folder", false)
                            .on_click(folder),
                    );
            }
            Some(t) => {
                let rel = pc_files::path::to_root_relative_path(&t.path, &root);
                let (rename, delete) = (t.clone(), t.clone());
                let (abs, reveal) = (t.path.clone(), t.path.clone());
                list =
                    list.child(item("files-rename", "edit", "Rename", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.files_open_dialog(
                                Operation::Rename,
                                rename.path.clone(),
                                rename.name.clone(),
                                window,
                                cx,
                            )
                        }),
                    ))
                    .child(
                        item("files-copy-path", "file-copy", "Copy path", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    abs.clone(),
                                ));
                                this.files_close_menu(cx);
                            }),
                        ),
                    )
                    .child(
                        item("files-copy-rel", "file-copy-2", "Copy relative path", false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    rel.clone(),
                                ));
                                this.files_close_menu(cx);
                            })),
                    )
                    .child(
                        item("files-reveal", "folder-received", reveal_label(), false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.files_close_menu(cx);
                                this.files_reveal(reveal.clone(), cx);
                            }),
                        ),
                    );
                if t.is_dir {
                    let (file, folder) = create_in(t.path.clone());
                    list = list
                        .child(rule())
                        .child(item("files-new-file", "file-add", "New file", false).on_click(file))
                        .child(
                            item("files-new-folder", "folder-add", "New folder", false)
                                .on_click(folder),
                        );
                }
                list = list.child(rule()).child(
                    item("files-delete", "delete-bin", "Delete", true).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.files_open_dialog(
                                Operation::Delete,
                                delete.path.clone(),
                                delete.name.clone(),
                                window,
                                cx,
                            )
                        },
                    )),
                );
            }
        }
        let corner = if menu.from_right {
            gpui_kit::Anchor::TopRight
        } else {
            gpui_kit::Anchor::TopLeft
        };
        let scrim = gpui_kit::deferred(
            div()
                .id("files-menu-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.files_close_menu(cx)),
                )
                .on_mouse_down(
                    gpui_kit::MouseButton::Right,
                    cx.listener(|this, _, _, cx| this.files_close_menu(cx)),
                ),
        )
        .with_priority(1);
        let popover = gpui_kit::deferred(
            gpui_kit::anchored()
                .position(menu.at)
                .anchor(corner)
                .snap_to_window_with_margin(px(8.))
                .child(pc_ui::popover::appear(
                    "files-menu-popup",
                    list.id("files-menu")
                        .occlude()
                        .text_color(p.c("foreground")),
                )),
        )
        .with_priority(2);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(scrim)
                .child(popover)
                .into_any_element(),
        )
    }

    /// The operation dialog (`SidebarFilesTree`'s CRUD dialog).
    pub(crate) fn render_files_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let d = self.files_dialog.as_ref()?;
        let p = Ui::get(cx).palette.clone();
        let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
        let root = self.files_panel.folder.clone().unwrap_or_default();
        // React names the folder by its full path (`dialogData.path`).
        let where_ = if d.path.is_empty() {
            root
        } else {
            d.path.clone()
        };
        let (title, description) = match d.op {
            Operation::CreateFile => ("Create file", format!("Create a new file in {where_}")),
            Operation::CreateFolder => {
                ("Create folder", format!("Create a new folder in {where_}"))
            }
            Operation::Rename => ("Rename", format!("Rename {}", d.name)),
            Operation::Delete => (
                "Delete",
                format!(
                    "Are you sure you want to delete {}? This action cannot be undone.",
                    d.name
                ),
            ),
        };
        let ready = d.op == Operation::Delete
            || d.input
                .as_ref()
                .is_some_and(|i| !i.read(cx).value().trim().is_empty());
        let disabled = d.busy || !ready;
        let primary = if d.op == Operation::Delete {
            p.c("destructive")
        } else {
            p.c("primary")
        };
        let primary_fg = if d.op == Operation::Delete {
            gpui_kit::white()
        } else {
            p.c("primary-foreground")
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(32.))
                .px_3()
                .rounded(px(8.))
                .typo(Typo::UiLabel)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .cursor_pointer()
                .child(label)
        };
        let card = div()
            .id("files-dialog")
            .w_full()
            .max_w(px(512.))
            .flex()
            .flex_col()
            .gap_4()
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
                            .typo(Typo::Markdown)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .text_color(p.c("muted-foreground"))
                            .child(description),
                    ),
            )
            .children(d.input.as_ref().map(|input| {
                div().py_2().child(
                    div()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .px_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.c("input"))
                        .bg(p.c("background"))
                        .child(Input::new(input).appearance(false).bordered(false).px_0()),
                )
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("files-dialog-cancel", "Cancel")
                            .border_1()
                            .border_color(p.c("border/60"))
                            .bg(p.try_c("surface-elevated").unwrap_or(p.c("background")))
                            .hover({
                                let h = p.c("interactive-hover");
                                move |s| s.bg(h)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.files_close_dialog(cx))),
                    )
                    .child(
                        button(
                            "files-dialog-confirm",
                            if d.op == Operation::Delete {
                                "Delete"
                            } else {
                                "Confirm"
                            },
                        )
                        .bg(primary)
                        .text_color(primary_fg)
                        .when(disabled, |b| b.opacity(0.5))
                        .when(!disabled, |b| b.hover(move |s| s.bg(primary.opacity(0.9))))
                        .on_click(cx.listener(|this, _, _, cx| this.files_submit_dialog(cx))),
                    ),
            );
        Some(
            div()
                .id("files-dialog-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .bg(backdrop)
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.files_close_dialog(cx)),
                )
                .child(card)
                .with_animation(
                    "files-dialog-enter",
                    gpui_kit::Animation::new(pc_ui::popover::ENTER)
                        .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
                    |d, t| d.opacity(t),
                )
                .into_any_element(),
        )
    }
}

/// `getRevealLabel` for this machine.
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(target_os = "windows") {
        "Open in File Explorer"
    } else {
        "Open in File Manager"
    }
}
