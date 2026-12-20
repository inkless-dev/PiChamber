//! The context panel's Files surface (`ContextPanel`'s file mode with `EditorTreeColumn` and
//! `SidebarFilesTree`): the folder's tree docked on the right (240 px, 200–480 by dragging its
//! left edge), or filling the panel while no file is open in a narrow panel; search replaces the
//! tree with hits. Directories load lazily through `pc_files::FilesTree`; files and folders
//! carry their Git change marks.

use std::time::Instant;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnimationExt as _, AnyElement, AppContext as _, Context, Entity, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    div, px,
};
use pc_files::tree::{
    Chrome, FilesTree, FinishOutcome, LoadFailure, LoadStart, TreeRow, TreeScope,
};
use pc_files::{FileMark, FileTreeStatusIndex, FilesApi as _, GitChange, SearchModel};
use pc_ui::{Icon, IconButton, Placement, Side, Typo, TypoExt as _, Ui};

use crate::shell::Shell;

/// `contextEditorTreeWidth`'s default and bounds.
pub const TREE_WIDTH: f32 = 240.;
const TREE_MIN: f32 = 200.;
const TREE_MAX: f32 = 480.;
/// `EDITOR_WITH_TREE_MIN_WIDTH`: narrower panels show the tree over the file, on request.
pub const EDITOR_WITH_TREE_MIN_WIDTH: f32 = 720.;
/// `EDITOR_MIN_WIDTH` and `EDITOR_TREE_FIT_MIN_WIDTH`.
const EDITOR_MIN: f32 = 280.;
const TREE_FIT_MIN: f32 = 160.;
/// `TREE_TOOLBAR_FOLD_WIDTH`.
const TOOLBAR_FOLD: f32 = 280.;
/// A row: `py-1` around `typography-meta`.
const ROW_H: f32 = 27.;
/// One nesting level: `ml-[15px] border-l pl-1.5`.
const INDENT: f32 = 22.;

pub struct FilesPanel {
    pub(crate) folder: Option<String>,
    tree: FilesTree,
    /// The tab whose unsaved changes the dialog asks about.
    pub(crate) confirm_close: Option<String>,
    search: SearchModel,
    search_input: Option<Entity<InputState>>,
    search_timer: Option<Task<()>>,
    git_seen: Option<Instant>,
    marks: FileTreeStatusIndex,
    /// The file open in the editor, if any.
    pub(crate) selected: Option<String>,
    pub(crate) tree_width: f32,
    pub(crate) tree_visible: bool,
    /// A crowded panel shows the tree over the file only when asked.
    pub(crate) crowded_shown: bool,
    resize: Option<(f32, f32)>,
    /// The panel's content width at the last render.
    pub(crate) panel_width: f32,
    /// The window's scale, for the file-type icons.
    pub(crate) scale: f32,
    scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
}

impl Default for FilesPanel {
    fn default() -> Self {
        Self {
            folder: None,
            tree: FilesTree::new(scope("")),
            confirm_close: None,
            search: SearchModel::new(Chrome::Desktop),
            search_input: None,
            search_timer: None,
            git_seen: None,
            marks: FileTreeStatusIndex::new("", &[], None),
            selected: None,
            tree_width: TREE_WIDTH,
            tree_visible: true,
            crowded_shown: false,
            resize: None,
            panel_width: 0.,
            scale: 1.,
            scroll: Default::default(),
        }
    }
}

fn scope(root: &str) -> TreeScope {
    TreeScope {
        runtime_key: "native".into(),
        root: root.to_owned(),
        show_gitignored: false,
        chrome: Chrome::Desktop,
    }
}

/// How the surface lays out at `panel_width` (`treeCrowdsFile`, `treeFillsPanel`,
/// `editorTreeShown`, `fitTreeWidth`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeLayout {
    pub fills: bool,
    pub overlay: bool,
    pub shown: bool,
    pub width: f32,
}

impl FilesPanel {
    pub fn layout(&self, panel_width: f32) -> TreeLayout {
        let narrow = panel_width < EDITOR_WITH_TREE_MIN_WIDTH;
        let has_file = self.selected.is_some();
        let crowds = has_file && narrow;
        let fills = !has_file && narrow;
        let shown = if fills {
            true
        } else if crowds {
            self.crowded_shown
        } else {
            self.tree_visible
        };
        let overlay = crowds || fills;
        let width = if overlay {
            panel_width
        } else {
            TREE_FIT_MIN.max(self.tree_width.min(panel_width - EDITOR_MIN))
        };
        TreeLayout {
            fills,
            overlay,
            shown,
            width,
        }
    }

    /// The header's tree button (`handleToggleEditorTree`).
    pub fn toggle_tree(&mut self, panel_width: f32) {
        if self.selected.is_some() && panel_width < EDITOR_WITH_TREE_MIN_WIDTH {
            self.crowded_shown = !self.crowded_shown;
        } else {
            self.tree_visible = !self.tree_visible;
        }
    }
}

impl Shell {
    /// Follow the panel's folder and its Git status; load the root the first time.
    pub(crate) fn files_panel_sync(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files_panel.folder.as_deref() != Some(folder) {
            let width = (self.files_panel.tree_width, self.files_panel.tree_visible);
            self.files_panel = FilesPanel {
                folder: Some(folder.to_owned()),
                tree: FilesTree::new(scope(folder)),
                tree_width: width.0,
                tree_visible: width.1,
                ..FilesPanel::default()
            };
            self.files_panel.tree.set_enabled(true);
            self.files_panel.tree.set_visible(true);
            self.files_panel.search.set_context(folder, false);
            self.files_load(folder.to_owned(), false, cx);
            // The folder's saved tabs and expanded folders come back.
            self.files_tabs.ensure_selected_path(folder);
            self.files_panel.selected = self.files_tabs.selected_path(folder).map(str::to_owned);
            for path in self.files_tabs.expanded_paths(folder).to_vec() {
                self.files_load(path, false, cx);
            }
            if let Some(path) = self.files_panel.selected.clone() {
                self.file_editor_open(path, false, window, cx);
            }
        }
        self.files_panel.scale = window.scale_factor();
        if self.files_panel.search_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
            cx.subscribe_in(&input, window, |this, input, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    let q = input.read(cx).value().to_string();
                    this.files_search_changed(q, cx);
                }
            })
            .detach();
            self.files_panel.search_input = Some(input);
        }
        if let Some(live) = self.live.as_mut() {
            live.ensure_git_status(folder, false);
            let fetched = live.git.fetched(folder);
            if fetched != self.files_panel.git_seen {
                self.files_panel.git_seen = fetched;
                let changes: Option<Vec<GitChange>> = live.git.status(folder).map(|s| {
                    s.files
                        .iter()
                        .map(|f| GitChange {
                            path: f.path.clone(),
                            index: f.index.chars().next().unwrap_or(' '),
                            working_dir: f.working_dir.chars().next().unwrap_or(' '),
                        })
                        .collect()
                });
                let open = self.files_tabs.open_paths(folder).to_vec();
                self.files_panel.marks =
                    FileTreeStatusIndex::new(folder, &open, changes.as_deref());
            }
        }
    }

    /// Load a directory (`refresh` asks again even when loaded).
    fn files_load(&mut self, path: String, refresh: bool, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let f = &mut self.files_panel;
        let ticket = if refresh {
            f.tree.begin_refresh(&path)
        } else {
            match f.tree.begin_load(&path) {
                LoadStart::Start(t) => Some(t),
                LoadStart::Skip | LoadStart::InFlight => None,
            }
        };
        let Some(ticket) = ticket else {
            return;
        };
        let Some(root) = f.folder.clone() else {
            return;
        };
        let http = live.http().clone();
        let task = cx.background_spawn(async move {
            http.fs_list(&root, &ticket.directory, true)
                .map(|l| l.entries)
                .map_err(|e| LoadFailure::from_error(&e))
                .map(|entries| (ticket.clone(), entries))
                .map_err(|e| (ticket, e))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let f = &mut this.files_panel;
                let outcome = match &result {
                    Ok((ticket, entries)) => f.tree.finish_load(ticket, Ok(entries)),
                    Err((ticket, e)) => f.tree.finish_load(ticket, Err(e.clone())),
                };
                if let (FinishOutcome::DirectoryRemoved { path }, Some(root)) =
                    (outcome, f.folder.clone())
                {
                    this.files_tabs
                        .remove_expanded_paths_by_prefix(&root, &path);
                    this.save_files();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// List a folder again after an operation (`refreshDirectory`; the root resets the tree).
    pub(crate) fn files_refresh_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.files_panel.folder.as_deref() == Some(path.as_str()) {
            self.files_refresh_root(cx);
        } else {
            self.files_load(path, true, cx);
        }
    }

    fn files_toggle_dir(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(root) = self.files_panel.folder.clone() else {
            return;
        };
        self.files_tabs.toggle_expanded(&root, &path);
        if self.files_tabs.expanded_paths(&root).contains(&path) {
            self.files_load(path, false, cx);
        }
        self.save_files();
        cx.notify();
    }

    fn files_refresh_root(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.files_panel;
        let Some(ticket) = f.tree.refresh_root() else {
            return;
        };
        let Some(root) = f.folder.clone() else {
            return;
        };
        let expanded = self.files_tabs.expanded_paths(&root).to_vec();
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let http = live.http().clone();
        let task = cx.background_spawn(async move {
            let r = http
                .fs_list(&root, &ticket.directory, true)
                .map(|l| l.entries)
                .map_err(|e| LoadFailure::from_error(&e));
            (ticket, r)
        });
        cx.spawn(async move |this, cx| {
            let (ticket, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                let f = &mut this.files_panel;
                f.tree
                    .finish_load(&ticket, result.as_deref().map_err(Clone::clone));
                // Expanded folders load again under the fresh root.
                for path in expanded {
                    this.files_load(path, false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn files_search_changed(&mut self, query: String, cx: &mut Context<Self>) {
        self.files_panel.search.set_query(query);
        self.files_panel.search_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(pc_files::search::DEBOUNCE)
                .await;
            let _ = this.update(cx, |this, cx| this.files_search_fire(cx));
        }));
        cx.notify();
    }

    fn files_search_fire(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.files_panel.search.fire() else {
            cx.notify();
            return;
        };
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let http = live.http().clone();
        let task = cx.background_spawn(async move {
            let r = http.find_files(&ticket.as_search());
            (ticket, r)
        });
        cx.spawn(async move |this, cx| {
            let (ticket, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.files_panel.search.finish(&ticket, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn files_clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.files_panel.search_input.clone() {
            input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        self.files_search_changed(String::new(), cx);
    }

    /// Open a file in the editor (`handleOpenFile`).
    pub(crate) fn files_open(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.files_panel.folder.clone() else {
            return;
        };
        self.files_tabs.add_open_path(&root, &path, true);
        self.files_tabs.set_selected_path(&root, Some(&path), true);
        self.files_panel.selected = Some(path.clone());
        self.files_panel.crowded_shown = false;
        self.files_panel.git_seen = None;
        self.file_editor_open(path, false, window, cx);
        self.save_files();
        cx.notify();
    }

    /// A tab's close button: unsaved changes ask first (`UnsavedChangesDialog`).
    pub(crate) fn files_close(&mut self, path: String, cx: &mut Context<Self>) {
        if self.open_files.get(&path).is_some_and(|f| f.dirty) {
            self.files_panel.confirm_close = Some(path);
        } else {
            self.files_close_now(path, cx);
        }
        cx.notify();
    }

    /// Close a tab: its neighbour (right, else left) becomes the selection.
    pub(crate) fn files_close_now(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(root) = self.files_panel.folder.clone() else {
            return;
        };
        self.files_panel.confirm_close = None;
        self.open_files.remove(&path);
        self.files_tabs.close_tab(&root, &path);
        self.files_panel.selected = self.files_tabs.selected_path(&root).map(str::to_owned);
        self.files_panel.git_seen = None;
        self.save_files();
        cx.notify();
    }

    /// Switch to an open tab.
    fn files_select(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.files_panel.folder.clone() else {
            return;
        };
        self.files_tabs.set_selected_path(&root, Some(&path), true);
        self.files_panel.selected = Some(path.clone());
        self.file_editor_open(path, false, window, cx);
        self.save_files();
        cx.notify();
    }

    /// The `files-view` document: tabs per folder and the tree column.
    pub(crate) fn save_files(&mut self) {
        let doc = serde_json::json!({
            "tabs": serde_json::to_value(&self.files_tabs).unwrap_or_default(),
            "treeWidth": self.files_panel.tree_width,
            "treeVisible": self.files_panel.tree_visible,
        });
        self.persist.save_files(doc);
    }

    /// The tree column (or the whole surface while it fills the panel).
    pub(crate) fn files_tree(
        &self,
        back_to_file: bool,
        width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let f = &self.files_panel;
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let muted = p.c("muted-foreground");
        let narrow = width < TOOLBAR_FOLD;
        let tool = |id: &'static str, icon: &'static str, label: &'static str| {
            IconButton::new(id, icon)
                .size(28.)
                .icon_size(16.)
                .tooltip(label, Placement::new(Side::Bottom, 6.))
        };
        let searching = f.search.is_active();
        let search = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .pr(px(6.))
            .rounded(px(6.))
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.files_panel.search.is_active() {
                    this.files_clear_search(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                Icon::new("search")
                    .size(14.)
                    .color(p.c("subtle-foreground")),
            )
            .children(f.search_input.as_ref().map(|input| {
                div().flex_1().min_w_0().child(
                    Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .typo(Typo::Meta),
                )
            }))
            .when(searching, |d| {
                d.child(
                    IconButton::new("files-search-clear", "close")
                        .size(16.)
                        .icon_size(14.)
                        .tone(pc_ui::Tone::Quiet)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.files_clear_search(window, cx)),
                        ),
                )
            });
        let mut toolbar = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(2.))
            .pl(px(6.))
            .pr_1()
            .border_b_1()
            .border_color(p.c("border/60"))
            .when(back_to_file, |d| {
                d.child(
                    pc_ui::text_button::Button::new("files-back", "Back to file")
                        .variant(pc_ui::text_button::Variant::Ghost)
                        .size(pc_ui::text_button::Size::Xs)
                        .icon("arrow-left")
                        .muted()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.files_panel.crowded_shown = false;
                            cx.notify();
                        })),
                )
            })
            .child(search);
        toolbar = toolbar.child(tool("files-new", "add", "New file or folder").on_click(
            cx.listener(|this, e: &gpui_kit::ClickEvent, _, cx| {
                this.files_open_menu(
                    crate::files_ops::FilesMenu {
                        target: None,
                        at: e.position(),
                        from_right: true,
                    },
                    cx,
                )
            }),
        ));
        if narrow {
            toolbar = toolbar.child(
                tool("files-refresh", "refresh", "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.files_refresh_root(cx))),
            );
        } else {
            toolbar = toolbar
                .child(
                    tool("files-refresh", "refresh", "Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.files_refresh_root(cx))),
                )
                .child(
                    tool(
                        "files-collapse",
                        "collapse-vertical",
                        "Collapse all folders",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(root) = this.files_panel.folder.clone() {
                            this.files_tabs.collapse_all(&root);
                            this.save_files();
                        }
                        cx.notify();
                    })),
                );
        }

        let note = |text: String, color| {
            div()
                .px_2()
                .py_1()
                .typo(Typo::Meta)
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let mut list = div().flex().flex_col();
        if searching {
            let view = f.search.view();
            if view.searching {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px_2()
                        .py_1()
                        .typo(Typo::Meta)
                        .text_color(muted)
                        .child(pc_ui::WorkingMark::new(muted).box_size(16.))
                        .child("Searching..."),
                );
            } else if view.failed {
                list = list.child(note(
                    "Search failed. Edit the search to try again.".into(),
                    p.c("status-error"),
                ));
            } else if view.results.is_empty() {
                list = list.child(note(
                    format!("No files match “{}”.", f.search.query().trim()),
                    muted,
                ));
            } else {
                let root = f.folder.clone().unwrap_or_default();
                let needle = f.search.query().trim().to_lowercase();
                for node in view.results {
                    let rel = node.relative_path.clone().unwrap_or_else(|| {
                        pc_files::path::to_root_relative_path(&node.path, &root)
                    });
                    list = list.child(self.search_row(&node.path, &rel, &needle, cx));
                }
            }
        } else if let Some(error) = f.tree.root_error() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .typo(Typo::Meta)
                    .text_color(muted)
                    .child(error.to_owned())
                    .child(
                        pc_ui::text_button::Button::new("files-root-refresh", "Refresh")
                            .variant(pc_ui::text_button::Variant::Outline)
                            .size(pc_ui::text_button::Size::Xs)
                            .icon("refresh")
                            .on_click(cx.listener(|this, _, _, cx| this.files_refresh_root(cx))),
                    ),
            );
        } else if !f.tree.has_tree() {
            list = list.child(note("Loading...".into(), muted));
        } else {
            let root = f.folder.clone().unwrap_or_default();
            for row in f.tree.rows(&self.files_tabs.expanded_set(&root)) {
                list = list.child(self.tree_row(row, cx));
            }
        }
        let (handle, smooth) = f.scroll.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.c("background"))
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(pc_ui::smooth_scroll::layer(
                        pc_ui::smooth_scroll::WheelTarget::Handle(handle.clone(), smooth),
                    ))
                    .child(
                        div()
                            .id("files-tree")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&handle)
                            .px_1()
                            .py_2()
                            .child(list),
                    ),
            )
            .into_any_element()
    }

    /// `SidebarFileRow`: the folder or file icon, the name, the change mark; the guides of the
    /// levels above it.
    fn tree_row(&self, row: TreeRow, cx: &Context<Self>) -> AnyElement {
        let f = &self.files_panel;
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let muted = p.c("muted-foreground");
        let depth = row.depth();
        let guides = (0..depth).map(|level| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(15. + level as f32 * INDENT))
                .w(px(1.))
                .bg(p.c("border/50"))
        });
        let indent = depth as f32 * INDENT;
        let shell = div()
            .relative()
            .flex_none()
            .children(guides.collect::<Vec<_>>());
        match row {
            TreeRow::LoadError {
                directory, message, ..
            } => shell
                .child(
                    div()
                        .ml(px(indent))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .typo(Typo::Meta)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.c("status-error"))
                                .child(message),
                        )
                        .child(
                            pc_ui::text_button::Button::new(
                                SharedString::from(format!("files-retry-{directory}")),
                                "Refresh",
                            )
                            .variant(pc_ui::text_button::Variant::Ghost)
                            .size(pc_ui::text_button::Size::Xs)
                            .icon("refresh")
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.files_load(directory.clone(), true, cx),
                            )),
                        ),
                )
                .into_any_element(),
            TreeRow::Node { node, expanded, .. } => {
                let dir = node.is_directory();
                let active = f.selected.as_deref() == Some(node.path.as_str());
                let icon: AnyElement = if dir {
                    Icon::new(if expanded { "folder-open" } else { "folder-3" })
                        .size(16.)
                        .color(muted)
                        .into_any_element()
                } else {
                    crate::file_icons::file_type_icon(
                        &node.path,
                        16.,
                        !p.dark,
                        self.files_panel.scale,
                    )
                };
                let mark: Option<AnyElement> = if dir {
                    f.marks
                        .folder_badge(&node.path)
                        .and_then(|b| folder_mark(b, &p))
                } else {
                    f.marks.file_mark(&node.path).and_then(|m| file_mark(m, &p))
                };
                let path = node.path.clone();
                let hover = p.c("interactive-hover/40");
                let selection = p.c("interactive-selection/70");
                let group = SharedString::from(format!("files-group-{}", node.path));
                let target = crate::files_ops::MenuTarget {
                    path: node.path.clone(),
                    name: node.name.clone(),
                    is_dir: dir,
                };
                let (t1, t2) = (target.clone(), target);
                let more = div()
                    .absolute()
                    .right(px(4.))
                    .top(px(1.5))
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .child(
                        IconButton::new(
                            SharedString::from(format!("files-more-{}", node.path)),
                            "more-2-fill",
                        )
                        .size(24.)
                        .icon_size(16.)
                        .tooltip("File menu", Placement::new(Side::Bottom, 6.))
                        .on_click(cx.listener(
                            move |this, e: &gpui_kit::ClickEvent, _, cx| {
                                this.files_open_menu(
                                    crate::files_ops::FilesMenu {
                                        target: Some(t1.clone()),
                                        at: e.position(),
                                        from_right: true,
                                    },
                                    cx,
                                )
                            },
                        )),
                    );
                shell
                    .group(group.clone())
                    .on_mouse_down(
                        gpui_kit::MouseButton::Right,
                        cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                            this.files_open_menu(
                                crate::files_ops::FilesMenu {
                                    target: Some(t2.clone()),
                                    at: e.position,
                                    from_right: false,
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("files-row-{}", node.path)))
                            .ml(px(indent))
                            .h(px(ROW_H))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(active, |d| d.bg(selection))
                            .when(!active, |d| d.hover(move |s| s.bg(hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if dir {
                                    this.files_toggle_dir(path.clone(), cx);
                                } else {
                                    this.files_open(path.clone(), window, cx);
                                }
                            }))
                            .child(icon)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .typo(Typo::Meta)
                                    .text_color(p.c("foreground"))
                                    .child(node.name.clone()),
                            )
                            .child(div().group_hover(group, |s| s.invisible()).children(mark)),
                    )
                    .child(more)
                    .into_any_element()
            }
        }
    }

    /// `FileListRow`: a search hit, name first (the match in semibold) then its folder.
    fn search_row(&self, path: &str, rel: &str, needle: &str, cx: &Context<Self>) -> AnyElement {
        let f = &self.files_panel;
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let (folder, name) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel),
        };
        let at = (!needle.is_empty())
            .then(|| name.to_lowercase().find(needle))
            .flatten()
            .filter(|&at| name.is_char_boundary(at) && name.is_char_boundary(at + needle.len()));
        let mut label = div()
            .flex()
            .min_w_0()
            .truncate()
            .text_color(p.c("foreground"));
        label = match at {
            Some(at) => label
                .child(name[..at].to_owned())
                .child(
                    div()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(name[at..at + needle.len()].to_owned()),
                )
                .child(name[at + needle.len()..].to_owned()),
            None => label.child(name.to_owned()),
        };
        let active = f.selected.as_deref() == Some(path);
        let mark = f.marks.file_mark(path).and_then(|m| file_mark(m, &p));
        let open = path.to_owned();
        let hover = p.c("interactive-hover/40");
        let selection = p.c("interactive-selection/70");
        div()
            .id(SharedString::from(format!("files-hit-{path}")))
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(6.))
            .px_2()
            .rounded(px(6.))
            .cursor_pointer()
            .typo(Typo::Meta)
            .when(active, |d| d.bg(selection))
            .when(!active, |d| d.hover(move |s| s.bg(hover)))
            .on_click(
                cx.listener(move |this, _, window, cx| this.files_open(open.clone(), window, cx)),
            )
            .child(crate::file_icons::file_type_icon(
                path,
                16.,
                !p.dark,
                self.files_panel.scale,
            ))
            .child(label)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_1()
                    .truncate()
                    .text_color(p.c("muted-foreground"))
                    .child(folder.to_owned()),
            )
            .children(mark)
            .into_any_element()
    }

    /// The tree's left-edge drag (`EditorTreeColumn`'s handle).
    pub(crate) fn files_tree_drag(&mut self, x: f32, cx: &mut Context<Self>) {
        let f = &mut self.files_panel;
        let Some((start_x, start_w)) = f.resize else {
            return;
        };
        let next = (start_w + start_x - x).clamp(TREE_MIN, TREE_MAX);
        let next = next.min(f.panel_width - EDITOR_MIN).max(TREE_FIT_MIN);
        if (next - f.tree_width).abs() >= 0.5 {
            f.tree_width = next.round();
            cx.notify();
        }
    }

    pub(crate) fn files_tree_drop(&mut self) {
        self.files_panel.resize = None;
    }
}

/// `FileChangeMark`: `M`, `A` or `D` in its status colour.
fn file_mark(mark: FileMark, p: &pc_ui::Palette) -> Option<AnyElement> {
    let (letter, color) = match mark {
        FileMark::GitModified => ("M", "status-warning"),
        FileMark::GitAdded => ("A", "status-success"),
        FileMark::GitDeleted => ("D", "status-error"),
        FileMark::Open => return None,
    };
    Some(
        div()
            .w(px(12.))
            .flex_none()
            .flex()
            .justify_center()
            .typo(Typo::Micro)
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(p.c(color))
            .child(letter)
            .into_any_element(),
    )
}

/// `FolderChangeMark`: a 6 px dot, amber with modified files, green with only new ones.
fn folder_mark(badge: pc_files::FolderBadge, p: &pc_ui::Palette) -> Option<AnyElement> {
    if badge.modified + badge.added == 0 {
        return None;
    }
    let color = if badge.modified > 0 {
        "status-warning"
    } else {
        "status-success"
    };
    Some(
        div()
            .w(px(12.))
            .flex_none()
            .flex()
            .justify_center()
            .child(div().size(px(6.)).rounded_full().bg(p.c(color)))
            .into_any_element(),
    )
}

impl Shell {
    /// The Files surface: the editor (or empty state) with the tree beside or over it.
    pub(crate) fn files_body(&self, cx: &Context<Self>) -> AnyElement {
        let f = &self.files_panel;
        let p = Ui::get(cx).palette.clone();
        let l = f.layout(f.panel_width);
        let editor = (!l.fills).then(|| {
            div()
                .relative()
                .h_full()
                .min_w_0()
                .flex_1()
                .child(self.file_editor_view(cx))
        });
        let back = l.overlay && !l.fills;
        let resizing = f.resize.is_some();
        let (hover, active) = (p.c("interactive-border/80"), p.c("interactive-border"));
        let column = l.shown.then(|| {
            div()
                .h_full()
                .w(px(l.width))
                .flex_none()
                .overflow_hidden()
                .bg(p.c("background"))
                .map(|d| {
                    if l.overlay {
                        d.absolute().top_0().bottom_0().right_0()
                    } else {
                        d.relative().border_l_1().border_color(p.c("border"))
                    }
                })
                .child(self.files_tree(back, l.width, cx))
                .when(!l.overlay, |d| {
                    d.child(
                        div()
                            .id("files-tree-resize")
                            .absolute()
                            .left_0()
                            .top_0()
                            .h_full()
                            .w(px(3.))
                            .cursor(gpui_kit::CursorStyle::ResizeLeftRight)
                            .when(resizing, |d| d.bg(active))
                            .when(!resizing, |d| d.hover(move |s| s.bg(hover)))
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, cx| {
                                    let f = &mut this.files_panel;
                                    f.resize = Some((f32::from(e.position.x), f.tree_width));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    )
                })
        });
        div()
            .relative()
            .size_full()
            .flex()
            .children(editor)
            .children(column)
            .into_any_element()
    }

    /// The header for Files: a tab per open file (or "Files"), then the tree toggle.
    pub(crate) fn files_header(&self, cx: &Context<Self>) -> AnyElement {
        let f = &self.files_panel;
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let l = f.layout(f.panel_width);
        let root = f.folder.clone().unwrap_or_default();
        let open = self.files_tabs.open_paths(&root);
        let mut strip = div()
            .id("files-tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_stretch()
            .overflow_x_scroll();
        if open.is_empty() {
            strip = strip.child(files_tab(
                "files-tab-empty".into(),
                None,
                "Files".into(),
                true,
                false,
                &p,
                f.scale,
                cx.listener(|_, _, _, _| {}),
                cx.listener(|this, _, window, cx| this.close_panel(window, cx)),
            ));
        }
        for path in open {
            let active = f.selected.as_deref() == Some(path.as_str());
            let dirty = self.open_files.get(path).is_some_and(|o| o.dirty);
            let name = path.rsplit('/').next().unwrap_or(path).to_owned();
            let (a, b) = (path.clone(), path.clone());
            strip = strip.child(files_tab(
                SharedString::from(format!("files-tab-{path}")),
                Some(path),
                name,
                active,
                dirty,
                &p,
                f.scale,
                cx.listener(move |this, _, window, cx| this.files_select(a.clone(), window, cx)),
                cx.listener(move |this, _, _, cx| this.files_close(b.clone(), cx)),
            ));
        }
        let has_file = f.selected.is_some();
        let width = f.panel_width;
        let shown = l.shown;
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_stretch()
            .child(strip)
            .when(has_file && !l.fills, |d| {
                let selected = p.c("interactive-selection");
                d.child(
                    div().flex().flex_none().items_center().pl_1().child(
                        div().rounded(px(6.)).when(shown, |d| d.bg(selected)).child(
                            IconButton::new("files-tree-toggle", "node-tree")
                                .size(32.)
                                .icon_size(16.)
                                .tooltip(
                                    if shown {
                                        "Hide file tree"
                                    } else {
                                        "Show file tree"
                                    },
                                    Placement::new(Side::Bottom, 4.),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.files_panel.toggle_tree(width);
                                    this.save_files();
                                    cx.notify();
                                })),
                        ),
                    ),
                )
            })
            .into_any_element()
    }

    /// `UnsavedChangesDialog` for the tab being closed.
    pub(crate) fn render_unsaved_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let path = self.files_panel.confirm_close.clone()?;
        let p = Ui::get(cx).palette.clone();
        let saving = self.open_files.get(&path).is_some_and(|f| f.saving);
        let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
        let success = p.c("status-success");
        let destructive = p.c("destructive");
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
        let (save_path, discard_path) = (path.clone(), path.clone());
        let card = div()
            .id("unsaved-dialog")
            .w_full()
            .max_w(px(448.))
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
                            .child("Unsaved changes"),
                    )
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .text_color(p.c("muted-foreground"))
                            .child("Save your edits before continuing?"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("unsaved-save", "Save changes")
                            .border_1()
                            .border_color(success.opacity(0.35))
                            .bg(success.opacity(0.1))
                            .text_color(success)
                            .hover(move |s| s.bg(success.opacity(0.2)))
                            .when(saving, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.file_save(save_path.clone(), true, cx)
                            })),
                    )
                    .child(
                        button("unsaved-discard", "Discard")
                            .bg(destructive)
                            .text_color(gpui_kit::white())
                            .hover(move |s| s.bg(destructive.opacity(0.9)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.files_close_now(discard_path.clone(), cx)
                            })),
                    ),
            );
        Some(
            div()
                .id("unsaved-backdrop")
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
                    cx.listener(|this, _, _, cx| {
                        this.files_panel.confirm_close = None;
                        cx.notify();
                    }),
                )
                .child(card)
                .with_animation(
                    "unsaved-enter",
                    gpui_kit::Animation::new(pc_ui::popover::ENTER)
                        .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
                    |d, t| d.opacity(t),
                )
                .into_any_element(),
        )
    }
}

impl FilesPanel {
    /// The tree column's saved width and visibility.
    pub fn restore(doc: &serde_json::Value) -> Self {
        Self {
            tree_width: doc["treeWidth"]
                .as_f64()
                .map_or(TREE_WIDTH, |w| (w as f32).clamp(TREE_MIN, TREE_MAX)),
            tree_visible: doc["treeVisible"].as_bool().unwrap_or(true),
            ..Self::default()
        }
    }
}

/// One header tab (`SortableTabsStrip`'s default variant): the file icon, the name, a dirty dot,
/// and its close button (shown on the active tab, on hover for the rest), underlined while active.
#[allow(clippy::too_many_arguments)]
fn files_tab(
    id: SharedString,
    path: Option<&str>,
    name: String,
    active: bool,
    dirty: bool,
    p: &pc_ui::Palette,
    scale: f32,
    on_select: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    on_close: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let group = SharedString::from(format!("{id}-group"));
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    div()
        .id(id.clone())
        .group(group.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .pl(px(12.))
        .pr(px(4.))
        .h_full()
        .max_w(px(224.))
        .cursor_pointer()
        .typo(Typo::UiLabel)
        .text_color(if active { fg } else { muted })
        .when(!active, |d| d.hover(move |s| s.text_color(fg)))
        .on_click(on_select)
        .children(path.map(|path| crate::file_icons::file_type_icon(path, 14., !p.dark, scale)))
        .child(div().min_w_0().truncate().child(name))
        .when(dirty, |d| {
            d.child(
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(fg.opacity(0.6)),
            )
        })
        .child(
            div()
                .when(!active, |d| {
                    d.invisible().group_hover(group, |s| s.visible())
                })
                .child(
                    IconButton::new(SharedString::from(format!("{id}-close")), "close")
                        .size(18.)
                        .icon_size(12.)
                        .tone(pc_ui::Tone::Quiet)
                        .on_click(on_close),
                ),
        )
        .when(active, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.))
                    .bg(fg),
            )
        })
        .into_any_element()
}
