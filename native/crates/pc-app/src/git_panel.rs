//! The context panel's Git surface (`GitView.tsx` on desktop): the header controls
//! (`GitUnifiedHeader`: branch, change scope, sync, the repository menu), the stacked list
//! of changed files (`DiffView` stacked, `MultiFileDiffEntry` headers; every file starts
//! collapsed) and the commit box pinned under it (`CommitSection`).
//!
//! The status is the one the header branch and the rail badge already read
//! (`Live::git`); the panel copies it into a [`GitStatusModel`] whenever a new one lands.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Sizable as _, Size as InputSize};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Bounds, Context, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px,
};
use pc_git::{ChangeScope, ChangeTone, GitStatusFile, GitStatusModel, describe_change, status};
use pc_ui::text_button::{Button, Size, Variant};
use pc_ui::{Icon, IconButton, Palette, Typo, TypoExt as _, Ui};

use pc_ui::tooltip::Tip as _;

use crate::model_controls::anchor_probe;
use crate::shell::Shell;

/// What a finished operation was, so its busy flag can clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitOpKind {
    Sync,
    Commit,
    File(String),
    /// A checkout or a new branch.
    Branch,
}

/// A finished Git panel operation (`Live::git_op`).
#[derive(Debug)]
pub struct GitOpReply {
    pub directory: String,
    pub kind: GitOpKind,
    pub toasts: Vec<pc_git::ops::Toast>,
    /// A commit was created: clear the message.
    pub committed: bool,
    /// Load the status (and remotes) again.
    pub refresh: bool,
}

/// The header's open menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitMenu {
    Scope,
    More,
    Branch,
}

#[derive(Default)]
pub struct GitPanel {
    pub(crate) folder: Option<String>,
    /// When the status the model holds was fetched.
    seen: Option<Instant>,
    pub model: GitStatusModel,
    pub scope: ChangeScope,
    expanded: HashSet<String>,
    pub diffs: crate::git_diff::Diffs,
    /// Large diffs the user chose to render anyway.
    forced: HashSet<String>,
    /// Files with a Stage, Unstage or Revert in flight.
    busy_files: HashSet<String>,
    message: Option<Entity<TextareaState>>,
    pub menu: Option<GitMenu>,
    files_scroll: (gpui_kit::ScrollHandle, pc_ui::smooth_scroll::SmoothScroll),
    /// Sync is folded into the repository menu (a narrow header with nothing to move).
    sync_folded: Cell<bool>,
    scope_anchor: Rc<Cell<Bounds<Pixels>>>,
    more_anchor: Rc<Cell<Bounds<Pixels>>>,
    branch_anchor: Rc<Cell<Bounds<Pixels>>>,
    /// The branch menu's search and create state, while it is open.
    pub(crate) branch: Option<crate::git_branch_menu::BranchMenu>,
    /// Enter picked "Create new branch...": show its field at the next render.
    pub(crate) branch_create_pending: bool,
}

/// The scopes the selector offers without a branch or turn diff (`ChangeScopeSelector`).
/// `NARROW_HEADER_WIDTH`.
const NARROW_HEADER_WIDTH: f32 = 420.;

const SCOPES: [ChangeScope; 3] = [ChangeScope::All, ChangeScope::Working, ChangeScope::Staged];

impl GitPanel {
    /// The files the scope shows, sorted by path (`useDiffViewState.changedFiles`).
    pub fn files(&self) -> Vec<&GitStatusFile> {
        self.model
            .entries()
            .iter()
            .filter(|f| match self.scope {
                ChangeScope::Staged => status::is_staged(f),
                ChangeScope::Working => status::is_working(f),
                _ => true,
            })
            .collect()
    }

    fn scope_count(&self, scope: ChangeScope) -> usize {
        let counts = self.model.counts();
        match scope {
            ChangeScope::Working => counts.working,
            ChangeScope::Staged => counts.staged,
            _ => counts.all,
        }
    }

    pub fn toggle_file(&mut self, path: &str) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
        }
    }

    pub fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    /// "Collapse all" once anything is open, else "Expand all".
    pub fn any_expanded(&self) -> bool {
        self.files().iter().any(|f| self.expanded.contains(&f.path))
    }

    pub fn expand_or_collapse_all(&mut self) {
        if self.any_expanded() {
            self.expanded.clear();
        } else {
            self.expanded = self.files().iter().map(|f| f.path.clone()).collect();
        }
    }

    pub fn set_scope(&mut self, scope: ChangeScope) {
        if self.scope != scope {
            self.scope = scope;
            self.expanded.clear();
        }
    }
}

/// `MultiFileDiffEntry`'s stage label (All scope only).
pub fn stage_label(scope: ChangeScope, file: &GitStatusFile) -> Option<&'static str> {
    if scope != ChangeScope::All {
        return None;
    }
    let (staged, working) = (status::is_staged(file), status::is_working(file));
    Some(match (staged, working) {
        (true, false) => "Staged",
        (true, true) => "Partly staged",
        _ => "Not staged",
    })
}

fn tone_color(tone: ChangeTone, p: &Palette) -> Hsla {
    p.c(match tone {
        ChangeTone::Info => "status-info",
        ChangeTone::Success => "status-success",
        ChangeTone::Error => "status-error",
        ChangeTone::Warning => "status-warning",
    })
}

fn toast_ok(text: String) -> pc_git::ops::Toast {
    pc_git::ops::Toast::success(text)
}

fn toast_err(text: String) -> pc_git::ops::Toast {
    pc_git::ops::Toast::error(text)
}

fn files_label(n: usize) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

impl Shell {
    /// Bring the panel up to date with the folder and its latest status.
    pub(crate) fn git_panel_sync(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.ensure_git_status(folder, false);
        let git = &mut self.git_panel;
        if git.folder.as_deref() != Some(folder) {
            *git = GitPanel {
                folder: Some(folder.to_owned()),
                ..GitPanel::default()
            };
        }
        live.ensure_git_remotes(folder, false);
        if let Some(remotes) = live.git_remotes.get(folder)
            && remotes.as_slice() != git.model.remotes()
        {
            git.model.set_remotes(remotes.clone());
        }
        let fetched = live.git.fetched(folder);
        if fetched != git.seen {
            git.seen = fetched;
            if let Some(status) = live.git.status(folder) {
                git.model.set_status(status.clone());
            }
        }
        // Opened files load (or refresh) their diff.
        let source = crate::git_diff::source_for(git.scope);
        let wanted: Vec<(String, String)> = git
            .files()
            .into_iter()
            .filter(|f| git.expanded.contains(&f.path))
            .map(|f| {
                let stat = git
                    .model
                    .diff_stat(&f.path)
                    .map(|s| (s.insertions, s.deletions));
                (f.path.clone(), crate::git_diff::signature(f, stat))
            })
            .collect();
        for (path, signature) in wanted {
            if git.diffs.want(&path, source, &signature) {
                live.git_diff(folder.to_owned(), path, source, signature);
            }
        }
        if git.message.is_none() {
            let editor = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 8)
                    .placeholder("Commit message")
            });
            cx.observe(&editor, |this, editor, cx| {
                let text = editor.read(cx).value().to_string();
                if text != this.git_panel.model.commit_message() {
                    this.git_panel.model.set_commit_message(text);
                    cx.notify();
                }
            })
            .detach();
            self.git_panel.message = Some(editor);
        }
    }

    /// The sync button, or "Fetch from <remote>" (`handleSyncAction`).
    fn git_sync(
        &mut self,
        action: pc_git::SyncAction,
        remote: Option<pc_git::GitRemote>,
        cx: &mut Context<Self>,
    ) {
        let (Some(live), Some(directory)) = (self.live.as_ref(), self.git_panel.folder.clone())
        else {
            return;
        };
        let model = &mut self.git_panel.model;
        if model.sync_action().is_some() {
            return;
        }
        let remote = remote.or_else(|| model.sync_view().remote);
        let tracking = model.status().and_then(|s| s.tracking()).map(str::to_owned);
        let remotes = model.remotes().to_vec();
        model.set_sync_action(Some(action));
        live.git_op(move |h| {
            let (toasts, refresh) = match pc_git::ops::run_sync(
                h,
                &directory,
                action,
                remote.as_ref(),
                tracking.as_deref(),
                &remotes,
            ) {
                Ok(pc_git::ops::SyncOutcome::Done(text)) => (vec![toast_ok(text)], true),
                Ok(pc_git::ops::SyncOutcome::Blocked(text)) | Err(text) => {
                    (vec![toast_err(text)], false)
                }
            };
            GitOpReply {
                directory,
                kind: GitOpKind::Sync,
                toasts,
                committed: false,
                refresh,
            }
        });
        cx.notify();
    }

    /// Commit, or Commit & sync (`handleCommit`).
    fn git_commit(&mut self, push_after: bool, cx: &mut Context<Self>) {
        let (Some(live), Some(directory)) = (self.live.as_ref(), self.git_panel.folder.clone())
        else {
            return;
        };
        let model = &mut self.git_panel.model;
        if !model.actions().commit {
            return;
        }
        // The worker gets a copy holding the message and the staged paths.
        let mut snapshot = GitStatusModel::new();
        if let Some(status) = model.status() {
            snapshot.set_status(status.clone());
        }
        snapshot.set_commit_message(model.commit_message().trim());
        let tracking = model.status().and_then(|s| s.tracking()).map(str::to_owned);
        let remotes = model.remotes().to_vec();
        model.set_commit_action(Some(if push_after {
            pc_git::CommitAction::CommitAndPush
        } else {
            pc_git::CommitAction::Commit
        }));
        live.git_op(move |h| {
            let report = pc_git::ops::run_commit(
                h,
                &directory,
                &snapshot,
                push_after,
                tracking.as_deref(),
                &remotes,
            );
            GitOpReply {
                directory,
                kind: GitOpKind::Commit,
                toasts: report.toasts,
                committed: report.committed,
                refresh: report.committed,
            }
        });
        cx.notify();
    }

    /// Stage, Unstage or Revert under an open file (`handleFileAction`).
    fn git_file_action(
        &mut self,
        path: String,
        action: pc_git::ops::FileAction,
        cx: &mut Context<Self>,
    ) {
        let (Some(live), Some(directory)) = (self.live.as_ref(), self.git_panel.folder.clone())
        else {
            return;
        };
        if !self.git_panel.busy_files.insert(path.clone()) {
            return;
        }
        live.git_op(move |h| {
            let result = pc_git::ops::run_file_action(h, &directory, &path, action);
            GitOpReply {
                directory,
                kind: GitOpKind::File(path),
                toasts: result.err().map(toast_err).into_iter().collect(),
                committed: false,
                refresh: true,
            }
        });
        cx.notify();
    }

    /// An operation finished: its toasts, the busy flag, and a fresh status.
    pub(crate) fn on_git_op(
        &mut self,
        reply: GitOpReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for t in &reply.toasts {
            let kind = match t.kind {
                pc_git::ops::ToastKind::Success => crate::toast::ToastKind::Success,
                pc_git::ops::ToastKind::Warning => crate::toast::ToastKind::Warning,
                pc_git::ops::ToastKind::Error => crate::toast::ToastKind::Error,
            };
            self.toast(kind, &t.text, t.detail.as_deref(), cx);
        }
        if reply.kind == GitOpKind::Branch {
            self.branch_op_done(cx);
        }
        let git = &mut self.git_panel;
        if git.folder.as_deref() == Some(reply.directory.as_str()) {
            match &reply.kind {
                GitOpKind::Sync => git.model.set_sync_action(None),
                GitOpKind::Commit => git.model.set_commit_action(None),
                GitOpKind::File(path) => {
                    git.busy_files.remove(path);
                }
                GitOpKind::Branch => {}
            }
            if reply.committed
                && let Some(editor) = &git.message
            {
                editor.update(cx, |s, cx| s.set_value("", window, cx));
                git.model.set_commit_message("");
            }
        }
        if reply.refresh
            && let Some(live) = self.live.as_mut()
        {
            live.ensure_git_status(&reply.directory, true);
            if reply.kind == GitOpKind::Sync {
                live.ensure_git_remotes(&reply.directory, true);
            }
        }
        cx.notify();
    }

    pub(crate) fn on_git_diff(
        &mut self,
        reply: crate::git_diff::DiffReply,
        cx: &mut Context<Self>,
    ) {
        let git = &mut self.git_panel;
        if git.folder.as_deref() == Some(reply.directory.as_str())
            && git
                .diffs
                .settle(&reply.path, reply.source, &reply.signature, reply.result)
        {
            cx.notify();
        }
    }

    fn git_menu(&mut self, menu: GitMenu, cx: &mut Context<Self>) {
        let git = &mut self.git_panel;
        git.menu = if git.menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
        git.branch = None;
        cx.notify();
    }

    pub(crate) fn close_git_menu(&mut self, cx: &mut Context<Self>) {
        self.git_panel.branch = None;
        self.git_panel.branch_create_pending = false;
        if self.git_panel.menu.take().is_some() {
            cx.notify();
        }
    }

    /// `GitUnifiedHeader`, in the panel header's slot (`flex min-w-0 flex-1 items-center
    /// overflow-hidden px-1`, then `gap-1`).
    /// `width` is the header row's (`headerRef`): under 420 px Sync folds into the menu unless
    /// it has commits to move.
    pub(crate) fn git_header(&self, width: f32, cx: &Context<Self>) -> AnyElement {
        let p = &Ui::get(cx).palette;
        let git = &self.git_panel;
        let Some(status) = git.model.status().filter(|s| s.is_repository()) else {
            return div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .px_3()
                .child(
                    Icon::new("git-branch")
                        .size(14.)
                        .color(p.c("muted-foreground")),
                )
                .child(
                    div()
                        .typo(Typo::UiLabel)
                        .font_weight(FontWeight::MEDIUM)
                        .child("Git"),
                )
                .into_any_element();
        };
        let branch = status
            .current()
            .filter(|b| *b != "HEAD")
            .unwrap_or("Detached HEAD")
            .to_owned();
        let hover = p.c("interactive-hover");
        // Branch: ghost `h-8 gap-1.5 px-2`, `git-branch` in primary, the name, a muted caret.
        let branch_button = div()
            .id("git-branch")
            .flex()
            .flex_shrink(1.)
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .relative()
            .h(px(32.))
            .px_2()
            .rounded(px(9.))
            .cursor_pointer()
            .when(git.menu == Some(GitMenu::Branch), |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .child(anchor_probe(&git.branch_anchor))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_branch_menu(window, cx)))
            .child(Icon::new("git-branch").size(16.).color(p.c("primary")))
            .child(
                pc_ui::middle_truncate::middle_truncate(branch)
                    .min_w_0()
                    .typo(Typo::UiLabel)
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                Icon::new("arrow-down-s")
                    .size(16.)
                    .color(p.c("foreground").opacity(0.6)),
            )
            .tip(
                "Current branch",
                pc_ui::Placement::new(pc_ui::Side::Bottom, 4.),
            );
        // Scope: `All 3 files` and a caret; the menu lists the scopes with their counts.
        let count = git.scope_count(git.scope);
        let scope_open = git.menu == Some(GitMenu::Scope);
        let scope_button = div()
            .id("git-scope")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .px_2()
            .rounded(px(9.))
            .when(scope_open, |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .typo(Typo::UiLabel)
            .child(anchor_probe(&git.scope_anchor))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(git.scope.label()),
            )
            .child(
                div()
                    .text_color(p.c("muted-foreground"))
                    .child(files_label(count)),
            )
            .child(
                Icon::new("arrow-down-s")
                    .size(16.)
                    .color(p.c("foreground").opacity(0.7)),
            )
            .on_click(cx.listener(|this, _, _, cx| this.git_menu(GitMenu::Scope, cx)));
        let sync = git.model.sync_view();
        let fold_sync = width < NARROW_HEADER_WIDTH && status.ahead == 0 && status.behind == 0;
        git.sync_folded.set(fold_sync);
        let sync_button = (!fold_sync).then(|| {
            let counted = !sync.counts.is_empty();
            div()
                .id("git-sync")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(32.))
                .rounded(px(9.))
                .map(|d| if counted { d.px_2() } else { d.w(px(32.)) })
                .when(!sync.enabled, |d| d.opacity(0.5))
                .when(sync.enabled, |d| d.hover(move |s| s.bg(hover)))
                .child(Icon::new("refresh").size(16.).color(p.c("foreground")))
                .when(counted, |d| {
                    d.child(div().typo(Typo::UiLabel).child(sync.counts.clone()))
                })
                .tip(
                    sync.tooltip.clone(),
                    pc_ui::Placement::new(pc_ui::Side::Bottom, 4.),
                )
                .when(sync.enabled, |d| {
                    d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                        this.git_sync(pc_git::SyncAction::Sync, None, cx)
                    }))
                })
        });
        let more = div()
            .relative()
            .flex_none()
            .child(anchor_probe(&git.more_anchor))
            .child(
                IconButton::new("git-more", "more-fill")
                    .size(32.)
                    .icon_size(16.)
                    .active(git.menu == Some(GitMenu::More))
                    .tooltip(
                        "Repository views",
                        pc_ui::Placement::new(pc_ui::Side::Bottom, 4.),
                    )
                    .on_click({
                        let shell = cx.entity().downgrade();
                        move |_, _, cx| {
                            let _ = shell.update(cx, |this, cx| this.git_menu(GitMenu::More, cx));
                        }
                    }),
            );
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .overflow_hidden()
            .px_1()
            .gap_1()
            .child(branch_button)
            .child(scope_button)
            .child(div().flex_1().min_w_0())
            .children(sync_button)
            .child(more)
            .into_any_element()
    }

    /// The open header menu, anchored under its button.
    pub(crate) fn git_menu_overlay(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let git = &self.git_panel;
        let menu = git.menu?;
        let p = &Ui::get(cx).palette;
        let hover = p.c("interactive-hover");
        let item = |id: SharedString, icon: Option<&'static str>, label: String| {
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
                .hover(move |s| s.bg(hover))
                .when_some(icon, |d, icon| {
                    d.child(Icon::new(icon).size(16.).color(p.c("muted-foreground")))
                })
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let (surface, bounds, corner) = match menu {
            GitMenu::Scope => {
                let mut list = pc_ui::popover::surface(p, None)
                    .w(px(160.))
                    .p_1()
                    .flex()
                    .flex_col();
                for scope in SCOPES {
                    let selected = git.scope == scope;
                    list = list.child(
                        item(
                            SharedString::from(format!("git-scope-{}", scope.label())),
                            None,
                            scope.label().to_owned(),
                        )
                        .child(
                            div()
                                .typo(Typo::Meta)
                                .text_color(p.c("muted-foreground"))
                                .child(git.scope_count(scope).to_string()),
                        )
                        .child(div().w(px(16.)).when(selected, |d| {
                            d.child(Icon::new("check").size(14.).color(p.c("foreground")))
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git_panel.set_scope(scope);
                            this.close_git_menu(cx);
                        })),
                    );
                }
                (list, git.scope_anchor.get(), gpui_kit::Anchor::TopLeft)
            }
            GitMenu::Branch => (
                self.branch_menu_surface(f32::from(window.viewport_size().height), cx),
                git.branch_anchor.get(),
                gpui_kit::Anchor::TopLeft,
            ),
            GitMenu::More => {
                let label = if git.any_expanded() {
                    "Collapse all"
                } else {
                    "Expand all"
                };
                let fetch_enabled = git.model.sync_view().fetch_enabled;
                let mut list = pc_ui::popover::surface(p, None)
                    .min_w(px(180.))
                    .max_w(px(360.))
                    .p_1()
                    .flex()
                    .flex_col();
                // Folded Sync comes first, when there is a remote to sync with.
                let sync = git.model.sync_view();
                if git.sync_folded.get() && sync.remote.is_some() {
                    let enabled = sync.enabled;
                    list = list.child(
                        item(
                            "git-sync-item".into(),
                            Some("refresh"),
                            "Sync changes".into(),
                        )
                        .when(!enabled, |d| d.opacity(0.5))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_git_menu(cx);
                            if enabled {
                                this.git_sync(pc_git::SyncAction::Sync, None, cx);
                            }
                        })),
                    );
                }
                // "Fetch from <remote>" with its URL under it (`SyncActions`).
                for remote in git.model.remotes() {
                    let r = remote.clone();
                    list = list.child(
                        item(
                            SharedString::from(format!("git-fetch-{}", remote.name)),
                            Some("refresh"),
                            format!("Fetch from {}", remote.name),
                        )
                        .when(!fetch_enabled, |d| d.opacity(0.5))
                        .child(
                            div()
                                .max_w(px(160.))
                                .truncate()
                                .typo(Typo::Meta)
                                .text_color(p.c("muted-foreground"))
                                .child(remote.fetch_url.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_git_menu(cx);
                            if fetch_enabled {
                                this.git_sync(pc_git::SyncAction::Fetch, Some(r.clone()), cx);
                            }
                        })),
                    );
                }
                if !git.model.remotes().is_empty() {
                    list = list.child(div().mx(px(-4.)).my(px(2.)).h(px(1.)).bg(p.c("border")));
                }
                // The repository views (`onOpenHistory`, `onOpenGraph`, `onOpenStashes`).
                use crate::git_history::HistoryMode;
                let list = list
                    .child(
                        item("git-history".into(), Some("history"), "History".into()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.open_history(HistoryMode::History, cx)
                            }),
                        ),
                    )
                    .child(
                        item("git-graph".into(), Some("git-branch"), "Graph".into()).on_click(
                            cx.listener(|this, _, _, cx| this.open_history(HistoryMode::Graph, cx)),
                        ),
                    )
                    .child(
                        item(
                            "git-stashes".into(),
                            Some("archive-stack"),
                            "Stashes".into(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.open_stashes(window, cx))),
                    )
                    .child(div().mx(px(-4.)).my(px(2.)).h(px(1.)).bg(p.c("border")));
                let list = list.child(
                    item(
                        "git-expand-all".into(),
                        Some("expand-up-down"),
                        label.into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_panel.expand_or_collapse_all();
                        this.close_git_menu(cx);
                    })),
                );
                (list, git.more_anchor.get(), gpui_kit::Anchor::TopRight)
            }
        };
        let position = match corner {
            gpui_kit::Anchor::TopRight => gpui_kit::point(bounds.right(), bounds.bottom() + px(4.)),
            _ => gpui_kit::point(bounds.left(), bounds.bottom() + px(4.)),
        };
        let scrim = gpui_kit::deferred(
            div()
                .id("git-menu-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_git_menu(cx)),
                ),
        )
        .with_priority(1);
        let popover = gpui_kit::deferred(
            gpui_kit::anchored()
                .position(position)
                .anchor(corner)
                .snap_to_window_with_margin(px(8.))
                .child(pc_ui::popover::appear(
                    "git-menu-popup",
                    surface
                        .id("git-menu")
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

    /// The panel body: the stacked file list and the commit box, or a state line.
    pub(crate) fn git_body(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = &Ui::get(cx).palette;
        let git = &self.git_panel;
        let centered = |content: AnyElement| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .child(content)
                .into_any_element()
        };
        let Some(status) = git.model.status() else {
            // `Checking repository...` beside the working mark.
            return centered(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .typo(Typo::UiLabel)
                    .text_color(p.c("muted-foreground"))
                    .child(pc_ui::WorkingMark::new(p.c("muted-foreground")).box_size(16.))
                    .child("Checking repository...")
                    .into_any_element(),
            );
        };
        if !status.is_repository() {
            return centered(
                div()
                    .typo(Typo::UiLabel)
                    .text_color(p.c("muted-foreground"))
                    .child("Not a git repository.")
                    .into_any_element(),
            );
        }
        let files = git.files();
        let ch =
            crate::git_diff::ch_width(&SharedString::from(Ui::get(cx).fonts.mono.clone()), window);
        if git.model.entries().is_empty() {
            return clean_state(p);
        }
        let list: AnyElement = if files.is_empty() {
            div()
                .p_4()
                .text_size(px(14.))
                .text_color(p.c("muted-foreground"))
                .child("Working tree clean, no changes to display")
                .into_any_element()
        } else {
            let rows = files
                .iter()
                .map(|f| self.git_file(f, ch, cx))
                .collect::<Vec<_>>();
            let (handle, smooth) = git.files_scroll.clone();
            div()
                .relative()
                .size_full()
                .child(pc_ui::smooth_scroll::layer(
                    pc_ui::smooth_scroll::WheelTarget::Handle(handle.clone(), smooth),
                ))
                .child(
                    div()
                        .id("git-files")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&handle)
                        .child(div().flex().flex_col().children(rows))
                        .child(div().h(px(64.)).flex_none()),
                )
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(div().flex_1().min_h_0().overflow_hidden().child(list))
            .child(self.commit_box(cx))
            .into_any_element()
    }

    /// `MultiFileDiffEntry`'s header row and, when open, its body.
    fn git_file(&self, file: &GitStatusFile, ch: f32, cx: &Context<Self>) -> AnyElement {
        let p = &Ui::get(cx).palette;
        let git = &self.git_panel;
        let expanded = git.is_expanded(&file.path);
        let change = describe_change(file);
        let (dir, name) = match file.path.rsplit_once('/') {
            Some((d, n)) => (Some(d.to_owned()), n.to_owned()),
            None => (None, file.path.clone()),
        };
        let stat = git.model.diff_stat(&file.path);
        let muted = p.c("muted-foreground");
        let hover = p.c("interactive-hover/50");
        let light = !p.dark;
        let path = file.path.clone();
        let header = div()
            .id(SharedString::from(format!("git-file-{}", file.path)))
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(36.))
            .px_3()
            .py_2()
            .cursor_pointer()
            .overflow_hidden()
            .text_color(muted)
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(if expanded {
                                    "arrow-down-s"
                                } else {
                                    "arrow-right-s"
                                })
                                .size(16.)
                                .color(p.c("foreground").opacity(0.7)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .typo(Typo::Micro)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tone_color(change.tone, p))
                            .child(change.code),
                    )
                    .child(div().flex_none().child(crate::file_icons::file_type_icon(
                        &file.path, 14., light, 1.,
                    )))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .typo(Typo::UiLabel)
                            .when_some(dir, |d, dir| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_start()
                                        .text_color(muted)
                                        .child(dir),
                                )
                                .child(div().flex_none().text_color(muted).child("/"))
                            })
                            .child(div().flex_none().text_color(p.c("foreground")).child(name)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .when_some(stage_label(git.scope, file), |d, label| {
                        d.child(div().typo(Typo::Micro).text_color(muted).child(label))
                    })
                    // `formatDiffTotals`: zero counts are left out, and both zero shows nothing.
                    .when_some(
                        stat.filter(|s| s.insertions > 0 || s.deletions > 0),
                        |d, s| {
                            d.child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .typo(Typo::Meta)
                                    .when(s.insertions > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(p.c("status-success"))
                                                .child(format!("+{}", s.insertions)),
                                        )
                                    })
                                    .when(s.deletions > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(p.c("status-error"))
                                                .child(format!("-{}", s.deletions)),
                                        )
                                    }),
                            )
                        },
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.git_panel.toggle_file(&path);
                cx.notify();
            }));
        div()
            .border_b_1()
            .border_color(p.c("interactive-border/40"))
            .child(
                div()
                    .border_b_1()
                    .border_color(p.c("interactive-border/35"))
                    .bg(p.c("surface-elevated/90"))
                    .child(header),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .bg(p.c("background"))
                        .child(self.diff_body(file, ch, cx))
                        .child(self.file_actions(file, cx)),
                )
            })
            .into_any_element()
    }

    /// The opened file's diff, or its loading, failed or large state.
    fn diff_body(&self, file: &GitStatusFile, ch: f32, cx: &Context<Self>) -> AnyElement {
        use crate::git_diff::DiffState;
        let ui = Ui::get(cx);
        let p = &ui.palette;
        let git = &self.git_panel;
        let source = crate::git_diff::source_for(git.scope);
        let state = git.diffs.get(&file.path, source).map(|e| &e.state);
        // `flex flex-col items-center gap-2 px-4 py-8 text-sm text-muted-foreground`
        let notice = || {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .px_4()
                .py_8()
                .text_size(px(14.))
                .text_color(p.c("muted-foreground"))
        };
        let link = |id: String, label: &'static str| {
            div()
                .id(SharedString::from(id))
                .cursor_pointer()
                .typo(Typo::UiLabel)
                .text_color(p.c("primary"))
                .hover(|s| s.underline())
                .child(label)
        };
        match state {
            Some(DiffState::Ready(d)) => {
                let changed = d.file.stats().changed_lines();
                if changed > crate::git_diff::LARGE_DIFF && !git.forced.contains(&file.path) {
                    let path = file.path.clone();
                    return notice()
                        .child(
                            div()
                                .typo(Typo::UiLabel)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.c("foreground"))
                                .child(format!("Large diff ({changed} changed lines)")),
                        )
                        .child(div().typo(Typo::Meta).child(
                            "Rendering may be slow. You can still view the diff by clicking below.",
                        ))
                        .child(
                            link(format!("git-force-{}", file.path), "Render anyway").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.git_panel.forced.insert(path.clone());
                                    cx.notify();
                                }),
                            ),
                        )
                        .into_any_element();
                }
                crate::git_diff::unified(
                    d,
                    ch,
                    &SharedString::from(ui.fonts.mono.clone()),
                    &SharedString::from(ui.fonts.sans.clone()),
                    p,
                )
            }
            Some(DiffState::Failed(message)) => {
                let path = file.path.clone();
                notice()
                    .child(
                        div()
                            .typo(Typo::UiLabel)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.c("foreground"))
                            .child("Failed to load diff"),
                    )
                    .child(
                        div()
                            .max_w(px(512.))
                            .typo(Typo::Meta)
                            .child(message.clone()),
                    )
                    .child(
                        link(format!("git-retry-{}", file.path), "Retry").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.git_panel.diffs.retry(&path, source);
                                cx.notify();
                            },
                        )),
                    )
                    .into_any_element()
            }
            _ => notice()
                .flex_row()
                .justify_center()
                .child(pc_ui::WorkingMark::new(p.c("muted-foreground")).box_size(16.))
                .child("Loading diff...")
                .into_any_element(),
        }
    }

    /// `FileDiffActions`: Unstage for a staged file; otherwise Revert then Stage (naming the
    /// unstaged part when the file is partly staged).
    fn file_actions(&self, file: &GitStatusFile, cx: &Context<Self>) -> impl IntoElement {
        use pc_git::ops::FileAction;
        let p = &Ui::get(cx).palette;
        let git = &self.git_panel;
        let busy = git.busy_files.contains(&file.path);
        let staged_view = match git.scope {
            ChangeScope::Staged => true,
            ChangeScope::Working => false,
            _ => status::is_staged(file) && !status::is_working(file),
        };
        let partly = stage_label(git.scope, file) == Some("Partly staged");
        let hover = p.c("interactive-hover");
        let button = |action: FileAction, icon: &'static str, label: &'static str, color: Hsla| {
            let path = file.path.clone();
            div()
                .id(SharedString::from(format!("git-{label}-{}", file.path)))
                .flex()
                .items_center()
                .gap_1()
                .h(px(24.))
                .px_2()
                .rounded(px(6.))
                .typo(Typo::Micro)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .when(busy, |d| d.opacity(0.5))
                .when(!busy, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git_file_action(path.clone(), action, cx)
                        }))
                })
                .child(Icon::new(icon).size(14.).color(color))
                .child(label)
        };
        let row = div()
            .flex()
            .justify_end()
            .gap_1()
            .border_t_1()
            .border_color(p.c("border/40"))
            .px_2()
            .py_1();
        if staged_view {
            row.child(button(
                FileAction::Unstage,
                "arrow-go-back",
                "Unstage",
                p.c("muted-foreground"),
            ))
        } else {
            let (revert, stage) = if partly {
                ("Revert unstaged", "Stage the rest")
            } else {
                ("Revert", "Stage")
            };
            row.child(button(
                FileAction::Discard,
                "arrow-go-back",
                revert,
                p.c("status-error"),
            ))
            .child(button(
                FileAction::Stage,
                "add",
                stage,
                p.c("status-success"),
            ))
        }
    }

    /// `CommitSection`: the title (and why it is off), the message, Commit and Commit & sync.
    fn commit_box(&self, cx: &Context<Self>) -> AnyElement {
        let p = &Ui::get(cx).palette;
        let git = &self.git_panel;
        let actions = git.model.actions();
        let editor = git.message.clone();
        div()
            .flex_none()
            .px_4()
            .pb_4()
            .pt_2()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .pt_2()
                    .pb_1()
                    .child(
                        div()
                            .typo(Typo::UiHeader)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Commit"),
                    )
                    .when_some(git.model.commit_hint(), |d, hint| {
                        d.child(
                            div()
                                .typo(Typo::Meta)
                                .text_color(p.c("muted-foreground"))
                                .child(hint),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pt_1()
                    .pb_3()
                    .when_some(editor, |d, editor| {
                        d.child(
                            div()
                                .w_full()
                                .rounded(px(10.))
                                .border_1()
                                .border_color(p.c("border/60"))
                                .bg(p.c("surface-elevated"))
                                // `px-3 py-2`: the medium textarea pads 10 × 8 itself.
                                .px(px(2.))
                                .typo(Typo::UiLabel)
                                .when(!actions.edit_commit_message, |d| d.opacity(0.5))
                                .child(
                                    Textarea::new(&editor)
                                        .appearance(false)
                                        .bordered(false)
                                        .with_size(InputSize::Medium),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1())
                            .child(
                                Button::new("git-commit", git.model.commit_button_label())
                                    .variant(Variant::Outline)
                                    .size(Size::Sm)
                                    .icon("git-commit")
                                    .disabled(!actions.commit)
                                    .on_click({
                                        let shell = cx.entity().downgrade();
                                        move |_, _, cx| {
                                            let _ = shell
                                                .update(cx, |this, cx| this.git_commit(false, cx));
                                        }
                                    }),
                            )
                            .child(
                                Button::new(
                                    "git-commit-sync",
                                    git.model.commit_and_sync_button_label(),
                                )
                                .variant(Variant::Default)
                                .size(Size::Sm)
                                .icon("arrow-up")
                                .disabled(!actions.commit_and_sync)
                                .on_click({
                                    let shell = cx.entity().downgrade();
                                    move |_, _, cx| {
                                        let _ =
                                            shell.update(cx, |this, cx| this.git_commit(true, cx));
                                    }
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// `GitEmptyState`: nothing to commit.
fn clean_state(p: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .py(px(40.))
        .px_4()
        .child(
            div().mb_4().child(
                Icon::new("git-commit")
                    .size(40.)
                    .color(p.c("subtle-foreground")),
            ),
        )
        .child(
            div()
                .mb_1()
                .typo(Typo::UiLabel)
                .font_weight(FontWeight::SEMIBOLD)
                .child("Working tree clean"),
        )
        .child(
            div()
                .typo(Typo::Meta)
                .text_color(p.c("muted-foreground"))
                .child("All changes have been committed"),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn panel(files: serde_json::Value) -> GitPanel {
        let mut panel = GitPanel::default();
        let status = serde_json::from_value(json!({"current": "main", "files": files})).unwrap();
        panel.model.set_status(status);
        panel
    }

    #[test]
    fn scopes_filter_and_label_files() {
        let mut p = panel(json!([
            {"path": "b.rs", "index": "M", "working_dir": " "},
            {"path": "a.rs", "index": " ", "working_dir": "M"},
            {"path": "c.rs", "index": "M", "working_dir": "M"},
            {"path": "n.rs", "index": "?", "working_dir": "?"}
        ]));
        let paths = |p: &GitPanel| p.files().iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&p), ["a.rs", "b.rs", "c.rs", "n.rs"]);
        let labels: Vec<_> = p.files().iter().map(|f| stage_label(p.scope, f)).collect();
        assert_eq!(
            labels,
            [
                Some("Not staged"),
                Some("Staged"),
                Some("Partly staged"),
                Some("Not staged")
            ]
        );
        p.set_scope(ChangeScope::Staged);
        assert_eq!(paths(&p), ["b.rs", "c.rs"]);
        assert_eq!(stage_label(p.scope, p.files()[0]), None);
        p.set_scope(ChangeScope::Working);
        assert_eq!(paths(&p), ["a.rs", "c.rs", "n.rs"]);
    }

    #[test]
    fn expand_all_then_collapse_all() {
        let mut p = panel(json!([
            {"path": "a.rs", "index": " ", "working_dir": "M"},
            {"path": "b.rs", "index": " ", "working_dir": "M"}
        ]));
        assert!(!p.any_expanded());
        p.expand_or_collapse_all();
        assert!(p.is_expanded("a.rs") && p.is_expanded("b.rs"));
        p.expand_or_collapse_all();
        assert!(!p.any_expanded());
        p.toggle_file("a.rs");
        assert!(p.any_expanded());
        // A scope change starts collapsed again.
        p.set_scope(ChangeScope::Working);
        assert!(!p.any_expanded());
    }
}
