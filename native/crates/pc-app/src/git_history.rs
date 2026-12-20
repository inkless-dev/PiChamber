//! The repository views' History dialog (`GitHistoryDialog` with `HistorySection` and
//! `HistoryCommitRow`): recent commits, newest first, 25 at a time with Load more; a row
//! opens to its changed files. Opened from the Git header's menu.

use std::collections::{HashMap, HashSet};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnimationExt as _, AnyElement, AppContext as _, Context, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use pc_git::GitHistoryApi as _;
use pc_git::model::{CommitFileEntry, GitLogEntry, GitLogOptions};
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

    pub(crate) fn render_history(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let h = self.history.as_ref()?;
        let p = Ui::get(cx).palette.clone();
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
                    list = list.child(self.commit_row(h, entry, cx));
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
    fn commit_row(&self, h: &HistoryDialog, entry: &GitLogEntry, cx: &Context<Self>) -> AnyElement {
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
                            list = list.child(file_row(f, &p));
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
fn file_row(f: &CommitFileEntry, p: &pc_ui::Palette) -> impl IntoElement {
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
