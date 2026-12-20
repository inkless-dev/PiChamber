//! The repository views' History dialog (`GitHistoryDialog` with `HistorySection` and
//! `HistoryCommitRow`): recent commits, newest first, 25 at a time with Load more; a row
//! opens to its changed files. Opened from the Git header's menu.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnimationExt as _, AnyElement, AppContext as _, Context, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_kit::{Entity, Focusable as _};
use pc_git::GitHistoryApi as _;
use pc_git::model::ResetMode;
use pc_git::model::{CommitFileEntry, GitLogEntry, GitLogOptions};
use pc_git::ops::CommitAction;
use pc_ui::text_button::{Button, Size, Variant};
use pc_ui::{IconButton, Typo, TypoExt as _, Ui};

use crate::shell::Shell;

/// `logMaxCount`'s start and step.
const PAGE: u32 = 25;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistoryMode {
    History,
    Graph,
}

/// `HISTORY_DIFF_LARGE_CHANGED_LINES`: bigger diffs wait for "Render anyway".
const LARGE_DIFF: u64 = 500;

enum FileDiff {
    Loading,
    Ready(std::sync::Arc<crate::git_diff::LoadedDiff>),
    Error,
}

pub struct HistoryDialog {
    pub mode: HistoryMode,
    folder: String,
    commits: Option<Vec<GitLogEntry>>,
    /// Graph mode: each commit's lanes, and how many lanes the log uses.
    lanes: HashMap<String, pc_git::graph::LanedCommit>,
    total_lanes: usize,
    error: Option<String>,
    loading: bool,
    max_count: u32,
    /// Bumped per log request so an older answer is dropped.
    request: u64,
    expanded: HashSet<String>,
    files: HashMap<String, Result<Vec<CommitFileEntry>, String>>,
    loading_files: HashSet<String>,
    /// Graph actions: the one awaiting Confirm, the commit with one running, the commit
    /// choosing a reset mode, and the "Create branch here" field.
    pending: Option<(String, CommitAction)>,
    busy: Option<String>,
    reset_choice: Option<String>,
    branch_here: Option<(String, Entity<InputState>)>,
    /// Per-file diffs inside commits, keyed by (commit, path).
    open_diffs: HashSet<(String, String)>,
    file_diffs: HashMap<(String, String), FileDiff>,
    forced: HashSet<(String, String)>,
    scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
}

impl Shell {
    pub(crate) fn open_history(&mut self, mode: HistoryMode, cx: &mut Context<Self>) {
        let Some(folder) = self.git_panel.folder.clone() else {
            return;
        };
        self.close_git_menu(cx);
        self.history = Some(HistoryDialog {
            mode,
            folder,
            commits: None,
            lanes: HashMap::new(),
            total_lanes: 1,
            error: None,
            loading: false,
            max_count: PAGE,
            request: 0,
            expanded: HashSet::new(),
            files: HashMap::new(),
            loading_files: HashSet::new(),
            pending: None,
            busy: None,
            reset_choice: None,
            branch_here: None,
            open_diffs: HashSet::new(),
            file_diffs: HashMap::new(),
            forced: HashSet::new(),
            scroll: Default::default(),
        });
        self.load_history(cx);
    }

    pub(crate) fn close_history(&mut self, cx: &mut Context<Self>) {
        if self.history.take().is_some() {
            cx.notify();
        }
    }

    /// (Re)load the log at the current size.
    fn load_history(&mut self, cx: &mut Context<Self>) {
        let (Some(live), Some(h)) = (self.live.as_ref(), self.history.as_mut()) else {
            return;
        };
        h.loading = true;
        h.request += 1;
        let request = h.request;
        let http = live.http().clone();
        let folder = h.folder.clone();
        let options = GitLogOptions {
            max_count: Some(h.max_count),
            ..Default::default()
        };
        let task = cx.background_spawn(async move {
            http.git_log(&folder, &options)
                .map(|log| log.all)
                .map_err(|e| pc_git::ops::error_text(&e, "Failed to load history"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(h) = this.history.as_mut().filter(|h| h.request == request) else {
                    return;
                };
                h.loading = false;
                match result {
                    Ok(commits) => {
                        if h.mode == HistoryMode::Graph {
                            let laned = pc_git::graph::assign_lanes(&commits);
                            h.total_lanes = laned.iter().map(|l| l.lane + 1).max().unwrap_or(1);
                            h.lanes = laned
                                .into_iter()
                                .map(|l| (l.commit.hash.clone(), l))
                                .collect();
                        }
                        h.commits = Some(commits);
                        h.error = None;
                    }
                    Err(e) => h.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        let (Some(live), Some(h)) = (self.live.as_ref(), self.history.as_mut()) else {
            return;
        };
        if !h.expanded.remove(&hash) {
            h.expanded.insert(hash.clone());
            // `onToggleCommit`: files load once per commit (a failure loads again).
            if !matches!(h.files.get(&hash), Some(Ok(_))) && h.loading_files.insert(hash.clone()) {
                let http = live.http().clone();
                let folder = h.folder.clone();
                let key = hash.clone();
                let task = cx.background_spawn(async move {
                    http.git_commit_files(&folder, &key)
                        .map(|r| r.files)
                        .map_err(|e| pc_git::ops::error_text(&e, "Failed to load files"))
                });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(h) = this.history.as_mut() {
                            h.loading_files.remove(&hash);
                            h.files.insert(hash, result);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// `toggleFileDiff`: open or close a file's diff, loading it the first time (a failed
    /// load tries again; a large one waits for Render anyway).
    fn toggle_file_diff(&mut self, hash: String, file: CommitFileEntry, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_mut() else {
            return;
        };
        let key = (hash.clone(), file.path.clone());
        if file.change_type == "R" || file.is_binary {
            if !h.open_diffs.remove(&key) {
                h.open_diffs.insert(key);
            }
            cx.notify();
            return;
        }
        let cached = h.file_diffs.get(&key);
        if h.open_diffs.contains(&key) && !matches!(cached, None | Some(FileDiff::Error)) {
            h.open_diffs.remove(&key);
            cx.notify();
            return;
        }
        h.open_diffs.insert(key.clone());
        let ready = matches!(cached, Some(FileDiff::Ready(_) | FileDiff::Loading));
        let large = file.insertions + file.deletions > LARGE_DIFF && !h.forced.contains(&key);
        if !ready && !large {
            self.load_file_diff(key, cx);
        }
        cx.notify();
    }

    fn load_file_diff(&mut self, key: (String, String), cx: &mut Context<Self>) {
        let (Some(live), Some(h)) = (self.live.as_ref(), self.history.as_mut()) else {
            return;
        };
        h.file_diffs.insert(key.clone(), FileDiff::Loading);
        let http = live.http().clone();
        let folder = h.folder.clone();
        let (hash, path) = key.clone();
        let task = cx.background_spawn(async move {
            http.git_commit_file_diff(&folder, &hash, &path, false)
                .ok()
                .map(|d| {
                    let patch = pc_diff::patch_from_texts(&path, &d.original, &d.modified, 3);
                    std::sync::Arc::new(crate::git_diff::prepare(&path, &patch))
                })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(h) = this.history.as_mut() {
                    h.file_diffs
                        .insert(key, result.map_or(FileDiff::Error, FileDiff::Ready));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A changed file's row and, open, its diff (`max-h-[400px]`, scrolling).
    fn commit_file(
        &self,
        h: &HistoryDialog,
        hash: &str,
        f: &CommitFileEntry,
        ch: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let ui = Ui::get(cx);
        let p = ui.palette.clone();
        let key = (hash.to_owned(), f.path.clone());
        let open = h.open_diffs.contains(&key);
        let sidebar = p.c("sidebar");
        let row = {
            let (hash, file) = (hash.to_owned(), f.clone());
            div()
                .id(SharedString::from(format!("commit-file-{hash}-{}", f.path)))
                .cursor_pointer()
                .rounded(px(4.))
                .when(open, |d| d.bg(sidebar.opacity(0.9)))
                .when(!open, |d| d.hover(move |s| s.bg(sidebar.opacity(0.4))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_file_diff(hash.clone(), file.clone(), cx)
                }))
                .child(file_row(f, open, &p))
        };
        let note = |text: String| {
            div()
                .px_3()
                .py_2()
                .text_size(px(14.))
                .text_color(p.c("muted-foreground"))
                .child(text)
                .into_any_element()
        };
        let body: Option<AnyElement> = open.then(|| {
            let changed = f.insertions + f.deletions;
            if f.change_type == "R" {
                note("Renamed file — diff not supported".into())
            } else if f.is_binary {
                note("Binary file — no diff available".into())
            } else if changed > LARGE_DIFF && !h.forced.contains(&key) {
                let k = key.clone();
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(format!("Large diff ({changed} changed lines)")),
                    )
                    .child(
                        div()
                            .typo(Typo::Meta)
                            .text_color(p.c("muted-foreground"))
                            .child("Rendering may be slow. You can still view the diff by clicking below."),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("render-anyway-{hash}-{}", f.path)))
                            .typo(Typo::Meta)
                            .text_color(p.c("primary"))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child("Render anyway")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(h) = this.history.as_mut() {
                                    h.forced.insert(k.clone());
                                }
                                this.load_file_diff(k.clone(), cx);
                            })),
                    )
                    .into_any_element()
            } else {
                match h.file_diffs.get(&key) {
                    None | Some(FileDiff::Loading) => note("Loading diff...".into()),
                    Some(FileDiff::Error) => {
                        let (hash, file) = (hash.to_owned(), f.clone());
                        div()
                            .id(SharedString::from(format!("diff-retry-{hash}-{}", f.path)))
                            .px_3()
                            .py_2()
                            .text_size(px(14.))
                            .text_color(p.c("muted-foreground"))
                            .cursor_pointer()
                            .child("Failed to load diff. Click to retry.")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_file_diff(hash.clone(), file.clone(), cx)
                            }))
                            .into_any_element()
                    }
                    Some(FileDiff::Ready(d)) => {
                        let mono = SharedString::from(ui.fonts.mono.clone());
                        let sans = SharedString::from(ui.fonts.sans.clone());
                        div()
                            .id(SharedString::from(format!("diff-{hash}-{}", f.path)))
                            .max_h(px(400.))
                            .overflow_y_scroll()
                            .child(crate::git_diff::unified(d, ch, &mono, &sans, &p))
                            .into_any_element()
                    }
                }
            }
        });
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(body.map(|b| {
                div()
                    .mx_2()
                    .mb_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.c("border/40"))
                    .overflow_hidden()
                    .child(b)
            }))
            .into_any_element()
    }

    /// A Graph action was confirmed: run it, then reload what it changed.
    fn run_commit_action(&mut self, hash: String, action: CommitAction, cx: &mut Context<Self>) {
        let (Some(live), Some(h)) = (self.live.as_ref(), self.history.as_mut()) else {
            return;
        };
        if h.busy.is_some() {
            return;
        }
        h.pending = None;
        h.busy = Some(hash.clone());
        let http = live.http().clone();
        let folder = h.folder.clone();
        let task = cx.background_spawn(async move {
            pc_git::ops::run_commit_action(&http, &folder, &hash, action)
        });
        cx.spawn(async move |this, cx| {
            let toasts = task.await;
            let _ = this.update(cx, |this, cx| this.commit_action_done(toasts, cx));
        })
        .detach();
        cx.notify();
    }

    fn commit_action_done(&mut self, toasts: Vec<pc_git::ops::Toast>, cx: &mut Context<Self>) {
        for t in &toasts {
            let kind = match t.kind {
                pc_git::ops::ToastKind::Success => crate::toast::ToastKind::Success,
                pc_git::ops::ToastKind::Warning => crate::toast::ToastKind::Warning,
                pc_git::ops::ToastKind::Error => crate::toast::ToastKind::Error,
            };
            self.toast(kind, &t.text, t.detail.as_deref(), cx);
        }
        let Some(h) = self.history.as_mut() else {
            return;
        };
        h.busy = None;
        h.branch_here = None;
        let folder = h.folder.clone();
        // `onActionSuccess`: status, branches and the log again.
        if let Some(live) = self.live.as_mut() {
            live.ensure_git_status(&folder, true);
            live.load_branches(&folder);
        }
        self.load_history(cx);
    }

    fn show_branch_here(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"));
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| match e {
            InputEvent::PressEnter { .. } => this.create_branch_here(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        if let Some(h) = self.history.as_mut() {
            h.branch_here = Some((hash, input));
        }
        cx.notify();
    }

    /// `handleCreateBranch`: a branch at this commit (no checkout, no toast on success).
    fn create_branch_here(&mut self, cx: &mut Context<Self>) {
        let (Some(live), Some(h)) = (self.live.as_ref(), self.history.as_mut()) else {
            return;
        };
        let Some((hash, input)) = &h.branch_here else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        if name.is_empty() || h.busy.is_some() {
            return;
        }
        let hash = hash.clone();
        h.busy = Some(hash.clone());
        let http = live.http().clone();
        let folder = h.folder.clone();
        let task = cx.background_spawn(async move {
            match http.git_create_branch(&folder, &name, Some(&hash)) {
                Ok(_) => Vec::new(),
                Err(e) => vec![pc_git::ops::Toast::error(pc_git::ops::error_text(
                    &e,
                    "Failed to create branch",
                ))],
            }
        });
        cx.spawn(async move |this, cx| {
            let toasts = task.await;
            let _ = this.update(cx, |this, cx| this.commit_action_done(toasts, cx));
        })
        .detach();
        cx.notify();
    }

    /// Graph mode's action row (or its confirmation banner) for an open commit.
    fn commit_actions(&self, h: &HistoryDialog, hash: &str, cx: &Context<Self>) -> AnyElement {
        let p = Ui::get(cx).palette.clone();
        let busy = h.busy.is_some();
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .py_2()
            .mb_2()
            .border_b_1()
            .border_color(p.c("border/30"));
        let small = |id: String, label: &'static str| {
            Button::new(SharedString::from(id), label)
                .variant(Variant::Outline)
                .size(Size::Xs)
                .disabled(busy)
        };
        if let Some((_, action)) = h.pending.as_ref().filter(|(p, _)| p == hash) {
            let (hash, action) = (hash.to_owned(), *action);
            let destructive = p.c("destructive");
            return bar
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .typo(Typo::Micro)
                        .text_color(p.c("muted-foreground"))
                        .child(action.confirm_message()),
                )
                .child(
                    div()
                        .id("commit-confirm")
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .px_2()
                        .rounded(px(7.))
                        .typo(Typo::Meta)
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .bg(destructive)
                        .text_color(gpui_kit::white())
                        .cursor_pointer()
                        .hover(move |s| s.bg(destructive.opacity(0.9)))
                        .when(busy, |d| d.opacity(0.5))
                        .child("Confirm")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_commit_action(hash.clone(), action, cx)
                        })),
                )
                .child(
                    Button::new("commit-cancel", "Cancel")
                        .variant(Variant::Ghost)
                        .size(Size::Xs)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(h) = this.history.as_mut() {
                                h.pending = None;
                            }
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let ask = |action: CommitAction| {
            let hash = hash.to_owned();
            cx.listener(
                move |this: &mut Shell,
                      _: &gpui_kit::ClickEvent,
                      _: &mut Window,
                      cx: &mut Context<Shell>| {
                    if let Some(h) = this.history.as_mut() {
                        h.pending = Some((hash.clone(), action));
                        h.reset_choice = None;
                    }
                    cx.notify();
                },
            )
        };
        if h.reset_choice.as_deref() == Some(hash) {
            // React picks the mode from a small menu; here the three modes replace the row.
            let mut bar = bar;
            for (mode, label) in [
                (ResetMode::Soft, "Soft — keep staged"),
                (ResetMode::Mixed, "Mixed — unstage changes"),
                (ResetMode::Hard, "Hard — discard all changes"),
            ] {
                bar = bar.child(
                    small(format!("reset-{mode:?}"), label)
                        .on_click(ask(CommitAction::Reset(mode))),
                );
            }
            return bar
                .child(
                    Button::new("reset-cancel", "Cancel")
                        .variant(Variant::Ghost)
                        .size(Size::Xs)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(h) = this.history.as_mut() {
                                h.reset_choice = None;
                            }
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let branch_here = h
            .branch_here
            .as_ref()
            .filter(|(p, _)| p == hash)
            .map(|(_, i)| i);
        let create: AnyElement = match branch_here {
            Some(input) => {
                let ready = !input.read(cx).value().trim().is_empty();
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(128.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .px_2()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(p.c("border/60"))
                            .bg(p.c("background"))
                            .text_size(px(12.))
                            .child(
                                Input::new(input)
                                    .appearance(false)
                                    .bordered(false)
                                    .px_0()
                                    .text_size(px(12.)),
                            ),
                    )
                    .child(
                        small("branch-here-create".into(), "Create")
                            .disabled(!ready || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.create_branch_here(cx))),
                    )
                    .into_any_element()
            }
            None => {
                let hash = hash.to_owned();
                Button::new("branch-here", "Create branch here")
                    .variant(Variant::Outline)
                    .size(Size::Xs)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_branch_here(hash.clone(), window, cx)
                    }))
                    .into_any_element()
            }
        };
        let reset_hash = hash.to_owned();
        bar.child(small("commit-checkout".into(), "Checkout").on_click(ask(CommitAction::Checkout)))
            .child(create)
            .child(
                small("commit-cherry-pick".into(), "Cherry-pick")
                    .on_click(ask(CommitAction::CherryPick)),
            )
            .child(small("commit-revert".into(), "Revert").on_click(ask(CommitAction::Revert)))
            .child(
                small("commit-reset".into(), "Reset...").on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(h) = this.history.as_mut() {
                            h.reset_choice = Some(reset_hash.clone());
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                small("commit-merge".into(), "Merge into current")
                    .on_click(ask(CommitAction::Merge)),
            )
            .child(
                small("commit-rebase".into(), "Rebase onto this")
                    .on_click(ask(CommitAction::Rebase)),
            )
            .into_any_element()
    }

    pub(crate) fn render_history(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let h = self.history.as_ref()?;
        let p = Ui::get(cx).palette.clone();
        let ch =
            crate::git_diff::ch_width(&SharedString::from(Ui::get(cx).fonts.mono.clone()), window);
        let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
        let height = f32::from(window.viewport_size().height) * 0.9 - 32.;
        let title = match h.mode {
            HistoryMode::History => "History",
            HistoryMode::Graph => "Graph",
        };
        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .typo(Typo::Markdown)
                            .line_height(px(14.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div().mr(px(24.)).child(
                            Button::new(
                                "history-refresh",
                                if h.loading { "Refreshing" } else { "Refresh" },
                            )
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .height(28.)
                            .pad_x(8.)
                            .icon("refresh")
                            .disabled(h.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load_history(cx))),
                        ),
                    ),
            )
            .child(
                div()
                    .typo(Typo::UiLabel)
                    .text_color(p.c("muted-foreground"))
                    .child("Browse recent commits and inspect changed files."),
            );
        let body: AnyElement = match (&h.commits, &h.error) {
            (None, Some(e)) => centered(e.clone(), &p),
            (None, None) => centered("Loading...".into(), &p),
            (Some(commits), _) if commits.is_empty() => centered("No commits found".into(), &p),
            (Some(commits), _) => {
                let mut list = div().flex().flex_col();
                for (i, entry) in commits.iter().enumerate() {
                    if i > 0 {
                        list = list.child(div().h(px(1.)).bg(p.c("border/60")));
                    }
                    list = list.child(self.commit_row(h, entry, ch, cx));
                }
                if commits.len() as u32 >= h.max_count {
                    list = list.child(
                        div()
                            .flex()
                            .justify_center()
                            .py_2()
                            .border_t_1()
                            .border_color(p.c("border/40"))
                            .child(
                                Button::new(
                                    "history-more",
                                    if h.loading { "Loading..." } else { "Load more" },
                                )
                                .variant(Variant::Ghost)
                                .size(Size::Xs)
                                .muted()
                                .disabled(h.loading)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(h) = this.history.as_mut() {
                                            h.max_count += PAGE;
                                        }
                                        this.load_history(cx);
                                    },
                                )),
                            ),
                    );
                }
                let (handle, smooth) = h.scroll.clone();
                div()
                    .relative()
                    .size_full()
                    .child(pc_ui::smooth_scroll::layer(
                        pc_ui::smooth_scroll::WheelTarget::Handle(handle.clone(), smooth),
                    ))
                    .child(
                        div()
                            .id("history-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&handle)
                            .child(list),
                    )
                    .into_any_element()
            }
        };
        let section = div()
            .flex_1()
            .min_h_0()
            .rounded(px(12.))
            .border_1()
            .border_color(p.c("border/60"))
            .bg(p.c("background").opacity(0.7))
            .overflow_hidden()
            .child(body);
        let card = div()
            .id("history-dialog")
            .relative()
            .w_full()
            .max_w(px(1024.))
            .h(px(height))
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
            .child(header)
            .child(section)
            .child(
                div().absolute().top(px(8.)).right(px(8.)).child(
                    IconButton::new("history-close", "close")
                        .size(28.)
                        .on_click(cx.listener(|this, _, _, cx| this.close_history(cx))),
                ),
            );
        Some(
            div()
                .id("history-backdrop")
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
                    cx.listener(|this, _, _, cx| this.close_history(cx)),
                )
                .child(card)
                .with_animation(
                    "history-dialog-enter",
                    gpui_kit::Animation::new(pc_ui::popover::ENTER)
                        .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
                    |d, t| d.opacity(t),
                )
                .into_any_element(),
        )
    }

    /// `HistoryCommitRow`: the dot, the subject, `author · date · hash` and Copy SHA; open, the
    /// changed files.
    fn commit_row(
        &self,
        h: &HistoryDialog,
        entry: &GitLogEntry,
        ch: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = Ui::get(cx).palette.clone();
        let expanded = h.expanded.contains(&entry.hash);
        let hash = entry.hash.clone();
        let short: String = entry.hash.chars().take(8).collect();
        let sidebar = p.c("sidebar");
        let graph = h.mode == HistoryMode::Graph;
        let laned = graph.then(|| h.lanes.get(&entry.hash)).flatten();
        // Graph rows: the lane slice fills the row's height (`-my-2 self-stretch`), so it
        // sits absolutely over a spacer of its width.
        let marker: AnyElement = match laned {
            Some(l) => div()
                .flex_none()
                .w(px(crate::git_graph_view::width(l, h.total_lanes)))
                .into_any_element(),
            None => div()
                .mt(px(8.))
                .size(px(8.))
                .flex_none()
                .rounded_full()
                .bg(p.c("status-success"))
                .into_any_element(),
        };
        let lane_column = laned.map(|l| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(12.))
                .w(px(crate::git_graph_view::width(l, h.total_lanes)))
                .child(crate::git_graph_view::segment(l, &p))
        });
        let hover = p.c("interactive-hover").opacity(0.4);
        let head = div()
            .id(SharedString::from(format!("commit-{}", entry.hash)))
            .relative()
            .flex()
            .items_start()
            .gap_3()
            .px_3()
            .py_2()
            .cursor_pointer()
            .when(graph, |d| d.hover(move |s| s.bg(hover)))
            .when(!graph && expanded, |d| d.bg(sidebar.opacity(0.9)))
            .when(!graph && !expanded, |d| {
                d.hover(move |s| s.bg(sidebar.opacity(0.4)))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_commit(hash.clone(), cx)))
            .children(lane_column)
            .child(marker)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(
                        graph
                            .then(|| crate::git_graph_view::badges(&entry.refs, &p))
                            .flatten(),
                    )
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::UiLabel)
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(entry.message.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .typo(Typo::Meta)
                            .text_color(p.c("muted-foreground"))
                            .child(div().min_w_0().truncate().child(format!(
                                "{} · {}",
                                entry.author_name,
                                commit_date(&entry.date)
                            )))
                            .child(div().flex_none().child("·"))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(SharedString::from(Ui::get(cx).fonts.mono.clone()))
                                    .child(short),
                            )
                            .child({
                                let full = entry.hash.clone();
                                IconButton::new(
                                    SharedString::from(format!("copy-{}", entry.hash)),
                                    "file-copy",
                                )
                                .size(20.)
                                .icon_size(12.)
                                .tooltip("Copy SHA", pc_ui::Placement::new(pc_ui::Side::Top, 8.))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                            full.clone(),
                                        ));
                                        this.toast(
                                            crate::toast::ToastKind::Success,
                                            "Copied SHA",
                                            None,
                                            cx,
                                        );
                                    },
                                ))
                            }),
                    ),
            );
        let files: Option<AnyElement> = expanded.then(|| {
            let content: AnyElement = if h.loading_files.contains(&entry.hash) {
                div()
                    .py_2()
                    .typo(Typo::Micro)
                    .text_color(p.c("muted-foreground"))
                    .child("Loading files...")
                    .into_any_element()
            } else {
                match h.files.get(&entry.hash) {
                    Some(Ok(files)) if !files.is_empty() => {
                        let mut list = div().flex().flex_col().gap(px(2.)).py_2();
                        for f in files {
                            list = list.child(self.commit_file(h, &entry.hash, f, ch, cx));
                        }
                        list.into_any_element()
                    }
                    Some(Err(e)) => div()
                        .py_2()
                        .typo(Typo::Micro)
                        .text_color(p.c("status-error"))
                        .child(e.clone())
                        .into_any_element(),
                    _ => div()
                        .py_2()
                        .typo(Typo::Micro)
                        .text_color(p.c("muted-foreground"))
                        .child("No files")
                        .into_any_element(),
                }
            };
            div()
                .px_3()
                .pb_2()
                .pl(px(32.))
                .border_t_1()
                .border_color(p.c("border/40"))
                .when(h.mode == HistoryMode::Graph, |d| {
                    d.child(self.commit_actions(h, &entry.hash, cx))
                })
                .child(content)
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .child(head)
            .children(files)
            .into_any_element()
    }
}

/// A changed file: its change letter in the status colour, the path, `+a/-d` or Binary.
fn file_row(f: &CommitFileEntry, open: bool, p: &pc_ui::Palette) -> impl IntoElement {
    let tone = match f.change_type.as_str() {
        "A" => p.c("status-success"),
        "D" => p.c("status-error"),
        "M" => p.c("status-warning"),
        "R" => p.c("status-info"),
        _ => p.c("muted-foreground"),
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .rounded(px(4.))
        .typo(Typo::Micro)
        .child(
            div()
                .w(px(12.))
                .flex_none()
                .text_center()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(tone)
                .child(f.change_type.clone()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(p.c("foreground"))
                .child(f.path.clone()),
        )
        .child(if f.is_binary {
            div()
                .flex_none()
                .text_color(p.c("muted-foreground"))
                .child("Binary")
        } else {
            div()
                .flex_none()
                .flex()
                .child(
                    div()
                        .text_color(p.c("status-success"))
                        .child(format!("+{}", f.insertions)),
                )
                .child(
                    div()
                        .mx(px(2.))
                        .text_color(p.c("muted-foreground"))
                        .child("/"),
                )
                .child(
                    div()
                        .text_color(p.c("status-error"))
                        .child(format!("-{}", f.deletions)),
                )
        })
        .child(
            pc_ui::Icon::new(if open {
                "arrow-down-s"
            } else {
                "arrow-right-s"
            })
            .size(12.)
            .color(p.c("muted-foreground")),
        )
}

fn centered(text: String, p: &pc_ui::Palette) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .typo(Typo::UiLabel)
        .text_color(p.c("muted-foreground"))
        .child(text)
        .into_any_element()
}

/// `formatCommitDate`: `Dec 20, 2026, 08:16 AM` in local time; unparsable dates as given.
pub fn commit_date(date: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(date.trim()) {
        Ok(d) => d
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y, %I:%M %p")
            .to_string(),
        Err(_) => date.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unparsable_dates_pass_through() {
        assert_eq!(commit_date("yesterday"), "yesterday");
        assert!(commit_date("2026-12-20T08:16:00+00:00").contains("2026"));
    }
}
