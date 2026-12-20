//! The pending-changes bar above the composer (`PendingChangesBar.tsx`) and the git status it
//! reads. The status loads when the open session's folder changes, unless one is under 5 s old
//! (`useGitStore.ensureStatus`), and again when a mutating tool this client saw running
//! finishes successfully (`ToolPart`'s `requestGitRefresh` hint, `fetchStatus`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use pc_git::model::GitStatus;
use pc_protocol::ToolState;
use pc_sync::model::{Message, PartBody};

/// `STATUS_STALE_THRESHOLD`.
const STALE: Duration = Duration::from_secs(5);

/// `GIT_REFRESH_MUTATING_TOOLS`.
const MUTATING_TOOLS: [&str; 5] = ["bash", "edit", "write", "apply_patch", "patch"];

/// How far back the tool watch looks: tools that finish belong to the live turn at the end.
const WATCHED_MESSAGES: usize = 40;

/// `GitChangedFile` (`extractGitChangedFiles`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub relative_path: String,
    pub insertions: u64,
    pub deletions: u64,
    /// The working-tree code, else the index code.
    pub status: String,
    pub staged: bool,
    pub working: bool,
}

/// The files a status lists as changed; none outside a repository or when clean.
pub fn changed_files(status: &GitStatus) -> Vec<ChangedFile> {
    if !status.is_repository() || status.is_clean == Some(true) {
        return Vec::new();
    }
    status
        .files
        .iter()
        .filter_map(|file| {
            let index = file.index.trim();
            let working = file.working_dir.trim();
            let code = if working.is_empty() { index } else { working };
            if code.is_empty() || code == "!" {
                return None;
            }
            let stats = status
                .diff_stats
                .as_ref()
                .and_then(|s| s.get(&file.path))
                .copied()
                .unwrap_or_default();
            Some(ChangedFile {
                relative_path: file.path.clone(),
                insertions: stats.insertions,
                deletions: stats.deletions,
                status: code.to_string(),
                staged: !index.is_empty() && index != "?",
                working: !working.is_empty() || index == "?",
            })
        })
        .collect()
}

/// What the bar's trigger shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

pub fn summary(files: &[ChangedFile]) -> Option<Summary> {
    (!files.is_empty()).then(|| Summary {
        files: files.len(),
        added: files.iter().map(|f| f.insertions).sum(),
        removed: files.iter().map(|f| f.deletions).sum(),
    })
}

/// `"1 file"` / `"N files"`; the trigger follows it with `changed`.
pub fn files_label(count: usize) -> String {
    if count == 1 {
        "1 file".to_string()
    } else {
        format!("{count} files")
    }
}

#[derive(Debug, Default)]
struct Entry {
    status: Option<GitStatus>,
    fetched: Option<Instant>,
    in_flight: bool,
    /// A refresh asked for while one was in flight runs when it lands.
    again: bool,
}

/// Git status per folder (`useGitStore.directories[].status`).
#[derive(Debug, Default)]
pub struct GitCache {
    entries: HashMap<String, Entry>,
}

impl GitCache {
    /// Whether to start a status call for `directory`. `force` is a refresh hint; otherwise
    /// a status under 5 s old is kept.
    pub fn want(&mut self, directory: &str, force: bool, now: Instant) -> bool {
        let entry = self.entries.entry(directory.to_string()).or_default();
        if entry.in_flight {
            entry.again |= force;
            return false;
        }
        if !force
            && entry
                .fetched
                .is_some_and(|at| now.duration_since(at) < STALE)
        {
            return false;
        }
        entry.in_flight = true;
        true
    }

    /// A status call finished. A failure keeps the previous status (a failed fetch is not an
    /// empty repository). Returns whether to fetch again (a hint arrived meanwhile).
    pub fn settle(&mut self, directory: &str, result: Option<GitStatus>, now: Instant) -> bool {
        let entry = self.entries.entry(directory.to_string()).or_default();
        entry.in_flight = false;
        if let Some(status) = result {
            entry.status = Some(status);
            entry.fetched = Some(now);
        }
        let again = std::mem::take(&mut entry.again);
        if again {
            entry.in_flight = true;
        }
        again
    }

    /// When `directory`'s shown status was fetched.
    pub fn fetched(&self, directory: &str) -> Option<Instant> {
        self.entries.get(directory)?.fetched
    }

    pub fn status(&self, directory: &str) -> Option<&GitStatus> {
        self.entries.get(directory)?.status.as_ref()
    }
}

/// Watches the open session's mutating tools. A tool counts once this client saw it running,
/// so history that loads already finished asks for nothing (`observedActiveGitToolRef`).
#[derive(Debug, Default)]
pub struct ToolWatch {
    session: Option<String>,
    running: HashSet<String>,
}

impl ToolWatch {
    /// Look at the session's latest messages; true when a watched tool just finished
    /// successfully.
    pub fn observe(&mut self, session: &str, messages: &[Message]) -> bool {
        if self.session.as_deref() != Some(session) {
            self.session = Some(session.to_string());
            self.running.clear();
        }
        let mut refresh = false;
        let start = messages.len().saturating_sub(WATCHED_MESSAGES);
        for message in &messages[start..] {
            for part in &message.parts {
                let PartBody::Tool(tool) = &part.body else {
                    continue;
                };
                let name = pc_timeline::tools::normalize_tool_name(&tool.name);
                if !MUTATING_TOOLS.contains(&name.as_str()) {
                    continue;
                }
                if tool.is_running() {
                    self.running.insert(part.id.clone());
                } else if self.running.remove(&part.id)
                    && tool.state == ToolState::Completed
                    && tool.is_error != Some(true)
                {
                    refresh = true;
                }
            }
        }
        refresh
    }
}

/// The pending-changes summary: branch icon, `N files changed`, `+added -removed`, and the
/// chevron (`typography-meta`). Pressing it toggles the changed-files popover above it.
pub fn summary_trigger(
    files: &[ChangedFile],
    open: bool,
    // The window scale factor (file-type icons rasterise at device pixels).
    scale: f32,
    cx: &gpui_kit::Context<crate::shell::Shell>,
) -> Option<gpui_kit::AnyElement> {
    use gpui_kit::prelude::FluentBuilder;
    use gpui_kit::{
        InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div,
    };
    use pc_ui::{Icon, Typo, TypoExt, Ui};
    let s = summary(files)?;
    let p = &Ui::get(cx).palette;
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    let trigger = div()
        .id("changes-trigger")
        .flex()
        .min_w_0()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .typo(Typo::Meta)
        .text_color(fg)
        .on_click(cx.listener(|this, event: &gpui_kit::ClickEvent, _, cx| {
            let press = match event {
                gpui_kit::ClickEvent::Mouse(m) => Some(m.down.position),
                _ => None,
            };
            this.toggle_changes(press, cx)
        }))
        .child(
            div()
                .flex_none()
                .child(Icon::new("git-branch").size(14.).color(muted)),
        )
        .child(div().flex_none().child(files_label(s.files)))
        .child(div().min_w_0().truncate().child("changed"))
        .child(stats(s.added, s.removed, p))
        .child(
            div().flex_none().child(
                Icon::new(if open { "arrow-up-s" } else { "arrow-down-s" })
                    .size(14.)
                    .color(muted),
            ),
        );
    Some(
        div()
            .relative()
            .min_w_0()
            .child(trigger)
            .when(open, |d| d.child(popover(files, scale, cx)))
            .into_any_element(),
    )
}

/// The pending-changes bar above an open session's composer: the summary, right-aligned
/// (`mb-3 pl-2 pr-1`).
pub fn bar(
    files: &[ChangedFile],
    open: bool,
    scale: f32,
    cx: &gpui_kit::Context<crate::shell::Shell>,
) -> Option<gpui_kit::AnyElement> {
    use gpui_kit::{IntoElement, ParentElement, Styled, div, px};
    let summary = summary_trigger(files, open, scale, cx)?;
    Some(
        div()
            .mb_3()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_end()
            .gap_2()
            .pl_2()
            .pr(px(4.))
            .child(summary)
            .into_any_element(),
    )
}

/// `+A -R` in success / error, each only when non-zero.
fn stats(added: u64, removed: u64, p: &pc_ui::Palette) -> gpui_kit::Div {
    use gpui_kit::prelude::FluentBuilder;
    use gpui_kit::{ParentElement, Styled, div};
    div()
        .flex()
        .flex_none()
        .gap_1()
        .when(added > 0, |d| {
            d.child(
                div()
                    .text_color(p.c("status-success"))
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |d| {
            d.child(
                div()
                    .text_color(p.c("status-error"))
                    .child(format!("-{removed}")),
            )
        })
}

/// `ChangedFilesList` in its popover (`changedFilesPopoverClassName`): `Changed files N`, then
/// a row per file (icon, muted folder, `/`, name, `+A -R`), at most 260 px before scrolling.
/// It opens 4 px above the trigger, right edges aligned; a press outside closes it.
fn popover(
    files: &[ChangedFile],
    scale: f32,
    cx: &gpui_kit::Context<crate::shell::Shell>,
) -> gpui_kit::AnyElement {
    use gpui_kit::prelude::FluentBuilder;
    use gpui_kit::{
        FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
        Styled, div, px,
    };
    use pc_ui::{Typo, TypoExt, Ui};
    let ui = Ui::get(cx);
    let p = &ui.palette;
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    let hover = p.c("interactive-hover");
    let header = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_2()
        .py_1()
        .typo(Typo::UiLabel)
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted)
        .child("Changed files")
        .child(div().typo(Typo::Meta).child(files.len().to_string()));
    let rows = files.iter().enumerate().map(|(ix, file)| {
        let (dir, name) = match file.relative_path.rsplit_once('/') {
            Some((dir, name)) => (Some(dir.to_string()), name.to_string()),
            None => (None, file.relative_path.clone()),
        };
        let path = div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .children(dir.map(|dir| {
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis_start()
                    .text_color(muted)
                    .child(dir)
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .when_dir(file.relative_path.contains('/'), muted)
                    .child(div().text_color(fg).child(name)),
            );
        div()
            .id(("changed-file", ix))
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .rounded(px(9.))
            .px_2()
            .py_1()
            .typo(Typo::UiLabel)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            // Opening the file's diff waits for the native diff view; the press closes.
            .on_click(cx.listener(|this, _, _, cx| this.close_changes(cx)))
            .child(crate::file_icons::file_type_icon(
                &file.relative_path,
                14.,
                !p.dark,
                scale,
            ))
            .child(path)
            .when(file.insertions > 0 || file.deletions > 0, |d| {
                d.child(stats(file.insertions, file.deletions, p).typo(Typo::Micro))
            })
    });
    pc_ui::popover::surface(p, Some(p.c("surface-elevated")))
        .id("changes-popover")
        .absolute()
        .bottom(px(19. + 4.))
        .right_0()
        .min_w(px(280.))
        .max_w(px(448.))
        .p_1()
        .occlude()
        .text_color(p.c("surface-elevated-foreground"))
        .on_mouse_down_out(
            cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, cx| {
                this.close_changes_from(Some(event.position), cx)
            }),
        )
        .child(header)
        .child(
            div()
                .id("changed-files")
                .max_h(px(260.))
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
}

/// The `/` before a nested file's name, muted.
trait WhenDir {
    fn when_dir(self, nested: bool, color: gpui_kit::Hsla) -> Self;
}

impl WhenDir for gpui_kit::Div {
    fn when_dir(self, nested: bool, color: gpui_kit::Hsla) -> Self {
        use gpui_kit::prelude::FluentBuilder;
        use gpui_kit::{ParentElement, Styled, div};
        self.when(nested, |d| d.child(div().text_color(color).child("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(value: serde_json::Value) -> GitStatus {
        serde_json::from_value(value).expect("status")
    }

    #[test]
    fn changed_files_follow_extract_git_changed_files() {
        let s = status(json!({
            "current": "main", "ahead": 0, "behind": 0, "isClean": false,
            "files": [
                {"path": "a.ts", "index": "M", "working_dir": " "},
                {"path": "b.ts", "index": " ", "working_dir": "M"},
                {"path": "new.ts", "index": "?", "working_dir": "?"},
                {"path": "ignored", "index": "!", "working_dir": "!"},
                {"path": "blank", "index": " ", "working_dir": " "}
            ],
            "diffStats": {"a.ts": {"insertions": 4, "deletions": 1}, "b.ts": {"insertions": 3, "deletions": 2}}
        }));
        let files = changed_files(&s);
        let paths: Vec<_> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(paths, ["a.ts", "b.ts", "new.ts"]);
        assert!(files[0].staged && !files[0].working);
        assert!(!files[1].staged && files[1].working);
        assert!(!files[2].staged && files[2].working);
        assert_eq!(
            summary(&files),
            Some(Summary {
                files: 3,
                added: 7,
                removed: 3
            })
        );
        assert_eq!(files_label(1), "1 file");
        assert_eq!(files_label(3), "3 files");
    }

    #[test]
    fn a_clean_tree_or_a_plain_folder_has_no_bar() {
        let clean = status(json!({"current": "main", "isClean": true, "files": []}));
        assert!(summary(&changed_files(&clean)).is_none());
        let plain = status(json!({"isGitRepository": false, "files": [], "branch": null}));
        assert!(changed_files(&plain).is_empty());
    }

    #[test]
    fn the_cache_keeps_fresh_status_and_coalesces_hints() {
        let mut cache = GitCache::default();
        let t0 = Instant::now();
        assert!(cache.want("/r", false, t0));
        // In flight: neither a mount nor a hint starts another call.
        assert!(!cache.want("/r", false, t0));
        assert!(!cache.want("/r", true, t0));
        // The hint runs once the call lands.
        let s = status(json!({"current": "main", "files": []}));
        assert!(cache.settle("/r", Some(s.clone()), t0));
        assert!(!cache.settle("/r", Some(s), t0));
        // Fresh: a mount within 5 s keeps it; a hint refreshes.
        assert!(!cache.want("/r", false, t0 + Duration::from_secs(4)));
        assert!(cache.want("/r", false, t0 + Duration::from_secs(6)));
    }

    fn turn(tools: &[(&str, &str, ToolState)]) -> Vec<Message> {
        let mut m = Message::new("m1", pc_sync::model::Role::Assistant, 0.0);
        m.parts = tools
            .iter()
            .enumerate()
            .map(|(i, (id, name, state))| pc_sync::model::Part {
                id: id.to_string(),
                aliases: Vec::new(),
                index: i as u32,
                streaming: false,
                body: PartBody::Tool(Box::new(pc_sync::model::ToolCall {
                    tool_call_id: id.to_string(),
                    name: name.to_string(),
                    input: None,
                    output: None,
                    render: None,
                    error: None,
                    metadata: None,
                    is_error: None,
                    state: state.clone(),
                    started_at: None,
                    ended_at: None,
                })),
            })
            .collect();
        vec![m]
    }

    #[test]
    fn a_mutating_tool_seen_running_refreshes_when_it_completes() {
        let mut watch = ToolWatch::default();
        // Loaded already finished: nothing.
        assert!(!watch.observe("s", &turn(&[("t0", "edit", ToolState::Completed)])));
        assert!(!watch.observe("s", &turn(&[("t1", "edit", ToolState::Running)])));
        assert!(watch.observe("s", &turn(&[("t1", "edit", ToolState::Completed)])));
        // Once only.
        assert!(!watch.observe("s", &turn(&[("t1", "edit", ToolState::Completed)])));
        // Reads, failures and cancellations ask for nothing.
        watch.observe(
            "s",
            &turn(&[
                ("r", "read", ToolState::Running),
                ("e", "Write", ToolState::Running),
            ]),
        );
        assert!(!watch.observe(
            "s",
            &turn(&[
                ("r", "read", ToolState::Completed),
                ("e", "Write", ToolState::Error)
            ])
        ));
        // Another session starts fresh.
        watch.observe("s", &turn(&[("b", "bash", ToolState::Running)]));
        assert!(!watch.observe("other", &turn(&[("b", "bash", ToolState::Completed)])));
    }

    #[test]
    fn a_failed_call_keeps_the_previous_status() {
        let mut cache = GitCache::default();
        let t0 = Instant::now();
        cache.want("/r", false, t0);
        cache.settle(
            "/r",
            Some(status(json!({"current": "main", "files": []}))),
            t0,
        );
        cache.want("/r", true, t0);
        cache.settle("/r", None, t0);
        assert!(cache.status("/r").is_some());
    }
}
