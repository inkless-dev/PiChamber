//! The Git header's branch menu (`BranchSelector`): a search box, "Create new branch...",
//! then local branches (ahead/behind, "Current") and remote branches. Picking one checks it
//! out; creating one makes it from the current branch, checks it out and pushes it with
//! `--set-upstream` (asking which remote when there are several). Arrow keys move the
//! highlight and Enter picks, as cmdk does.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use pc_ui::{Icon, Typo, TypoExt as _, Ui};

use crate::git_panel::{GitMenu, GitOpKind, GitOpReply};
use crate::shell::Shell;

pub struct BranchMenu {
    search: Entity<InputState>,
    /// The new-branch field, while creating.
    create: Option<Entity<InputState>>,
    /// Several remotes: pick where the new branch goes.
    remote_step: bool,
    creating: bool,
    /// The keyboard highlight among the visible items.
    highlight: usize,
}

/// One pickable row.
#[derive(Clone, PartialEq)]
enum Item {
    Create,
    Local(String),
    Remote(String),
}

impl Shell {
    /// The branch button: open the menu (loading the branches), or close it.
    pub(crate) fn toggle_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_panel.menu == Some(GitMenu::Branch) {
            self.close_git_menu(cx);
            return;
        }
        let Some(folder) = self.git_panel.folder.clone() else {
            return;
        };
        if let Some(live) = self.live.as_mut() {
            live.load_branches(&folder);
            live.ensure_git_remotes(&folder, false);
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search branches..."));
        cx.subscribe_in(&search, window, |this, _, e: &InputEvent, _, cx| match e {
            InputEvent::Change => {
                if let Some(m) = this.git_panel.branch.as_mut() {
                    m.highlight = 0;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.branch_pick_highlighted(cx),
            _ => {}
        })
        .detach();
        search.read(cx).focus_handle(cx).focus(window, cx);
        self.git_panel.branch = Some(BranchMenu {
            search,
            create: None,
            remote_step: false,
            creating: false,
            highlight: 0,
        });
        self.git_panel.menu = Some(GitMenu::Branch);
        cx.notify();
    }

    /// The rows the menu shows for the current search.
    fn branch_items(&self, cx: &Context<Self>) -> (Vec<Item>, Vec<String>, Vec<String>) {
        let Some(menu) = self.git_panel.branch.as_ref() else {
            return Default::default();
        };
        let term = menu.search.read(cx).value().to_lowercase();
        let all = self
            .git_panel
            .folder
            .as_ref()
            .and_then(|f| self.live.as_ref()?.branches.get(f))
            .map(|b| b.all.clone())
            .unwrap_or_default();
        let keep = |b: &String| term.is_empty() || b.to_lowercase().contains(&term);
        let local: Vec<String> = pc_git::branches::local_branches(&all)
            .into_iter()
            .filter(keep)
            .collect();
        let remote: Vec<String> = pc_git::branches::remote_branches(&all)
            .into_iter()
            .filter(keep)
            .collect();
        let mut items = Vec::new();
        if term.is_empty() && menu.create.is_none() && !menu.remote_step {
            items.push(Item::Create);
        }
        items.extend(local.iter().cloned().map(Item::Local));
        items.extend(remote.iter().cloned().map(Item::Remote));
        (items, local, remote)
    }

    fn branch_pick_highlighted(&mut self, cx: &mut Context<Self>) {
        let (items, _, _) = self.branch_items(cx);
        let Some(menu) = self.git_panel.branch.as_ref() else {
            return;
        };
        if let Some(item) = items.get(menu.highlight.min(items.len().saturating_sub(1))) {
            self.branch_pick(item.clone(), None, cx);
        }
    }

    /// Arrow keys over the menu: move the highlight. `true` when taken.
    pub(crate) fn branch_menu_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if self.git_panel.menu != Some(GitMenu::Branch) {
            return false;
        }
        let (items, _, _) = self.branch_items(cx);
        let Some(menu) = self.git_panel.branch.as_mut() else {
            return false;
        };
        if menu.create.is_some() || items.is_empty() {
            return false;
        }
        let last = items.len() - 1;
        menu.highlight = match key {
            "down" => (menu.highlight + 1).min(last),
            "up" => menu.highlight.saturating_sub(1),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        cx.notify();
        true
    }

    fn branch_pick(&mut self, item: Item, window: Option<&mut Window>, cx: &mut Context<Self>) {
        match item {
            Item::Create => {
                if let Some(window) = window {
                    self.branch_show_create(window, cx);
                } else {
                    // Enter on the Create row: the field needs the window, so wait for the
                    // next click. (The search's Enter has no window to hand.)
                    self.git_panel.branch_create_pending = true;
                    cx.notify();
                }
            }
            Item::Local(name) | Item::Remote(name) => self.branch_checkout(name, cx),
        }
    }

    fn branch_show_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("New branch name"));
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| match e {
            InputEvent::PressEnter { .. } => this.branch_create(None, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        if let Some(m) = self.git_panel.branch.as_mut() {
            m.create = Some(input);
        }
        cx.notify();
    }

    /// Render-time: a Create picked by Enter gets its field now that there's a window.
    pub(crate) fn branch_menu_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.git_panel.branch_create_pending) {
            self.branch_show_create(window, cx);
        }
    }

    fn branch_cancel_create(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.git_panel.branch.as_mut() {
            m.create = None;
            m.remote_step = false;
        }
        cx.notify();
    }

    fn branch_checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        let (Some(live), Some(directory)) = (self.live.as_ref(), self.git_panel.folder.clone())
        else {
            return;
        };
        let current = self
            .git_panel
            .model
            .status()
            .and_then(|s| s.current())
            .map(str::to_owned);
        live.git_op(move |h| {
            let outcome = pc_git::ops::checkout_branch(h, &directory, &branch, current.as_deref());
            let toasts = match outcome {
                None => Vec::new(),
                Some(Ok(text)) => vec![pc_git::ops::Toast::success(text)],
                Some(Err(text)) => vec![pc_git::ops::Toast::error(text)],
            };
            GitOpReply {
                directory,
                kind: GitOpKind::Branch,
                toasts,
                committed: false,
                refresh: true,
            }
        });
        self.close_git_menu(cx);
    }

    /// Create the typed branch; with several remotes and none chosen, ask which first.
    fn branch_create(&mut self, remote: Option<pc_git::GitRemote>, cx: &mut Context<Self>) {
        let remotes = self.git_panel.model.remotes().to_vec();
        let Some(menu) = self.git_panel.branch.as_mut() else {
            return;
        };
        let Some(input) = &menu.create else {
            return;
        };
        let name = pc_git::ops::sanitize_branch_name(&input.read(cx).value());
        if name.is_empty() || menu.creating {
            return;
        }
        if remote.is_none() && remotes.len() > 1 {
            menu.remote_step = true;
            cx.notify();
            return;
        }
        let remote = remote.or_else(|| remotes.first().cloned()).map(|r| r.name);
        menu.creating = true;
        let (Some(live), Some(directory)) = (self.live.as_ref(), self.git_panel.folder.clone())
        else {
            return;
        };
        let current = self
            .git_panel
            .model
            .status()
            .and_then(|s| s.current())
            .map(str::to_owned);
        live.git_op(move |h| {
            let toasts = match pc_git::ops::create_branch(
                h,
                &directory,
                &name,
                current.as_deref(),
                remote.as_deref(),
            ) {
                Ok(toasts) => toasts,
                Err(text) => vec![pc_git::ops::Toast::error(text)],
            };
            GitOpReply {
                directory,
                kind: GitOpKind::Branch,
                toasts,
                committed: false,
                refresh: true,
            }
        });
        cx.notify();
    }

    /// A branch operation finished.
    pub(crate) fn branch_op_done(&mut self, cx: &mut Context<Self>) {
        if self.git_panel.menu == Some(GitMenu::Branch) {
            self.close_git_menu(cx);
        }
        if let (Some(live), Some(folder)) = (self.live.as_mut(), self.git_panel.folder.clone()) {
            live.load_branches(&folder);
        }
    }

    /// The menu's surface (`w-72 p-0 max-h-[60vh]`).
    pub(crate) fn branch_menu_surface(&self, viewport_h: f32, cx: &Context<Self>) -> Div {
        let p = Ui::get(cx).palette.clone();
        let surface = pc_ui::popover::surface(&p, None)
            .w(px(288.))
            .max_h(px(viewport_h * 0.6))
            .flex()
            .flex_col()
            .overflow_hidden();
        let Some(menu) = self.git_panel.branch.as_ref() else {
            return surface;
        };
        let (items, local, remote) = self.branch_items(cx);
        let highlight = menu.highlight.min(items.len().saturating_sub(1));
        let current = self
            .git_panel
            .model
            .status()
            .and_then(|s| s.current())
            .map(str::to_owned);
        let info = self
            .git_panel
            .folder
            .as_ref()
            .and_then(|f| self.live.as_ref()?.branches.get(f))
            .map(|b| b.branches.clone())
            .unwrap_or_default();
        let loaded = self.git_panel.folder.as_ref().is_some_and(|f| {
            self.live
                .as_ref()
                .is_some_and(|l| l.branches.contains_key(f))
        });

        // `CommandInput`: `h-8 border-b px-3`, the search icon at 50%.
        let search = div()
            .h(px(32.))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(p.c("border"))
            .child(
                div()
                    .flex_none()
                    .opacity(0.5)
                    .child(Icon::new("search").size(16.).color(p.c("foreground"))),
            )
            .child(
                div().flex_1().min_w_0().typo(Typo::Meta).child(
                    Input::new(&menu.search)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .text_size(px(13.))
                        .line_height(px(19.)),
                ),
            );

        let row = |id: SharedString, index: Option<usize>| {
            let selected = index.is_some_and(|i| i == highlight);
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .typo(Typo::Meta)
                .when(selected, |d| {
                    d.bg(p.c("interactive-selection"))
                        .text_color(p.c("interactive-selection-foreground"))
                })
        };
        let heading = |text: &'static str| {
            div()
                .px_2()
                .py(px(6.))
                .typo(Typo::Meta)
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(p.c("muted-foreground"))
                .child(text)
        };
        let separator = || div().h(px(1.)).bg(p.c("border"));
        let index_of = |item: &Item| items.iter().position(|i| i == item);

        // The top group: Create, the new-branch field, or the remote choice.
        let top: Option<AnyElement> = if menu.remote_step {
            let name = menu
                .create
                .as_ref()
                .map(|i| pc_git::ops::sanitize_branch_name(&i.read(cx).value()))
                .unwrap_or_default();
            let mut col = div().flex().flex_col().gap_1().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_1()
                    .child(
                        div()
                            .id("branch-remote-back")
                            .cursor_pointer()
                            .child(
                                Icon::new("arrow-left")
                                    .size(16.)
                                    .color(p.c("muted-foreground")),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.git_panel.branch.as_mut() {
                                    m.remote_step = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .typo(Typo::Meta)
                            .text_color(p.c("muted-foreground"))
                            .child("Push")
                            .child(
                                div()
                                    .text_color(p.c("foreground"))
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .child("to"),
                    ),
            );
            for remote in self.git_panel.model.remotes() {
                let r = remote.clone();
                col = col.child(
                    row(
                        SharedString::from(format!("branch-remote-{}", remote.name)),
                        None,
                    )
                    .flex_col()
                    .items_start()
                    .gap(px(2.))
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .text_color(p.c("foreground"))
                            .child(remote.name.clone()),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .typo(Typo::Micro)
                            .text_color(p.c("muted-foreground"))
                            .child(remote.push_url.clone()),
                    )
                    .when(menu.creating, |d| d.opacity(0.5))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.branch_create(Some(r.clone()), cx)),
                    ),
                );
            }
            Some(div().px_2().py(px(6.)).child(col).into_any_element())
        } else if let Some(input) = &menu.create {
            let ready = !pc_git::ops::sanitize_branch_name(&input.read(cx).value()).is_empty();
            let icon_button = |id: &'static str, icon: &'static str, enabled: bool| {
                div()
                    .id(id)
                    .flex_none()
                    .when(enabled, |d| d.cursor_pointer())
                    .when(!enabled, |d| d.opacity(0.5))
                    .child(Icon::new(icon).size(16.).color(p.c("muted-foreground")))
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .child(
                        div().flex_1().min_w_0().typo(Typo::Meta).child(
                            Input::new(input)
                                .appearance(false)
                                .bordered(false)
                                .px_0()
                                .text_size(px(13.))
                                .line_height(px(19.)),
                        ),
                    )
                    .child(if menu.creating {
                        pc_ui::WorkingMark::new(p.c("primary"))
                            .small()
                            .into_any_element()
                    } else {
                        icon_button("branch-create-go", "add", ready)
                            .on_click(cx.listener(|this, _, _, cx| this.branch_create(None, cx)))
                            .into_any_element()
                    })
                    .child(
                        icon_button("branch-create-cancel", "close", !menu.creating)
                            .on_click(cx.listener(|this, _, _, cx| this.branch_cancel_create(cx))),
                    )
                    .into_any_element(),
            )
        } else {
            index_of(&Item::Create).map(|index| {
                row("branch-create".into(), Some(index))
                    .child(Icon::new("add").size(16.).color(p.c("muted-foreground")))
                    .child("Create new branch...")
                    .on_mouse_move(
                        cx.listener(move |this, _, _, cx| this.branch_hover(Some(index), cx)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.branch_pick(Item::Create, Some(window), cx)
                    }))
                    .into_any_element()
            })
        };

        let mut local_group = div()
            .p_1()
            .flex()
            .flex_col()
            .child(heading("Local branches"));
        for name in &local {
            let ahead_behind = info
                .get(name)
                .filter(|i| i.ahead.unwrap_or(0) > 0 || i.behind.unwrap_or(0) > 0)
                .map(|i| {
                    format!(
                        "{} ahead · {} behind",
                        i.ahead.unwrap_or(0),
                        i.behind.unwrap_or(0)
                    )
                });
            let item = Item::Local(name.clone());
            let index = index_of(&item);
            local_group = local_group.child(
                row(SharedString::from(format!("branch-local-{name}")), index)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .typo(Typo::UiLabel)
                                    .text_color(p.c("foreground"))
                                    .child(name.clone()),
                            )
                            .children(ahead_behind.map(|t| {
                                div()
                                    .typo(Typo::Micro)
                                    .text_color(p.c("muted-foreground"))
                                    .child(t)
                            })),
                    )
                    .when(current.as_deref() == Some(name.as_str()), |d| {
                        d.child(
                            div()
                                .typo(Typo::Micro)
                                .text_color(p.c("primary"))
                                .child("Current"),
                        )
                    })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| this.branch_hover(index, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.branch_pick(item.clone(), Some(window), cx)
                    })),
            );
        }
        if local.is_empty() {
            local_group = local_group.child(empty_row(
                if loaded {
                    "No local branches"
                } else {
                    "Loading..."
                },
                &p,
            ));
        }
        let mut remote_group = div()
            .p_1()
            .flex()
            .flex_col()
            .child(heading("Remote branches"));
        for name in &remote {
            let item = Item::Remote(name.clone());
            let index = index_of(&item);
            remote_group = remote_group.child(
                row(SharedString::from(format!("branch-remote-{name}")), index)
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::UiLabel)
                            .text_color(p.c("foreground"))
                            .child(name.clone()),
                    )
                    .on_mouse_move(cx.listener(move |this, _, _, cx| this.branch_hover(index, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.branch_pick(item.clone(), Some(window), cx)
                    })),
            );
        }
        if remote.is_empty() {
            remote_group = remote_group.child(empty_row(
                if loaded {
                    "No remote branches"
                } else {
                    "Loading..."
                },
                &p,
            ));
        }
        let searching = !menu.search.read(cx).value().is_empty();
        let list = div()
            .id("branch-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when(
                searching && local.is_empty() && remote.is_empty() && loaded,
                |d| {
                    d.child(
                        div()
                            .py_6()
                            .text_center()
                            .typo(Typo::UiLabel)
                            .child("No branches found."),
                    )
                },
            )
            .children(top.map(|t| div().p_1().child(t)))
            .child(separator())
            .child(local_group)
            .child(separator())
            .child(remote_group);
        surface
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
                if this.branch_menu_key(&e.keystroke.key, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(search)
            .child(list)
    }

    fn branch_hover(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if let (Some(m), Some(i)) = (self.git_panel.branch.as_mut(), index)
            && m.highlight != i
        {
            m.highlight = i;
            cx.notify();
        }
    }
}

fn empty_row(text: &'static str, p: &pc_ui::Palette) -> impl IntoElement {
    div()
        .flex()
        .justify_center()
        .px_2()
        .py(px(6.))
        .typo(Typo::Meta)
        .text_color(p.c("muted-foreground"))
        .opacity(0.5)
        .child(text)
}
