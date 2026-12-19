//! [`GitStatusModel`]: everything the Git panel shows about the working
//! tree, minus the drawing. It holds the last authoritative status plus the
//! panel's own state (selection, commit message, running actions, queued
//! stage/unstage requests) and derives the groups, counts, labels and
//! enabled actions the React panel (`GitView.tsx`, `ChangesPanel.tsx`,
//! `CommitSection.tsx`, `SyncActions.tsx`, `InProgressOperationBanner.tsx`,
//! `ChangeScopeSelector.tsx`, `GitEmptyState.tsx`) shows.
//!
//! Strings are the React panel's English literals, kept verbatim.
//!
//! Status freshness follows `useGitStore`: a status fetch takes a
//! [`StatusTicket`] when it starts, and its answer is dropped if an
//! optimistic stage/unstage happened since (an older answer must not undo
//! a newer local move).

use std::collections::BTreeSet;

use crate::branches::tracking_remote;
use crate::collate::locale_cmp;
use crate::model::{DiffStat, GitRemote, GitStatus, GitStatusFile};
use crate::panel::*;
use crate::queue::{IndexMutation, IndexMutationQueue};
use crate::status::{self, IndexDirection};
use crate::strings::*;

// ---------------------------------------------------------------- model

/// See the module docs.
#[derive(Debug, Default)]
pub struct GitStatusModel {
    status: Option<GitStatus>,
    entries: Vec<GitStatusFile>,
    staged: Vec<usize>,
    unstaged: Vec<usize>,
    /// Bumped by every optimistic move.
    mutation_revision: u64,
    selection: Option<Selection>,
    collapsed: BTreeSet<GroupId>,
    queue: IndexMutationQueue,
    moving: BTreeSet<String>,
    reverting: BTreeSet<String>,
    reverting_all: bool,
    commit_message: String,
    commit_action: Option<CommitAction>,
    sync_action: Option<SyncAction>,
    operation_action: Option<OperationAction>,
    stash_running: bool,
    loading: bool,
    remotes: Vec<GitRemote>,
}

impl GitStatusModel {
    pub fn new() -> Self {
        Self::default()
    }

    // -- status

    /// The status shown (authoritative or optimistic).
    pub fn status(&self) -> Option<&GitStatus> {
        self.status.as_ref()
    }

    /// `None` until a status arrived; `Some(false)` for a non-repository.
    pub fn is_git_repo(&self) -> Option<bool> {
        self.status.as_ref().map(GitStatus::is_repository)
    }

    /// Ticket for a status fetch that starts now.
    pub fn status_ticket(&self) -> StatusTicket {
        StatusTicket(self.mutation_revision)
    }

    /// Apply a fetched status unless an optimistic move happened after its
    /// ticket was taken. Returns whether it was applied.
    pub fn apply_status(&mut self, ticket: StatusTicket, status: GitStatus) -> bool {
        if ticket.0 != self.mutation_revision {
            return false;
        }
        self.set_status(status);
        true
    }

    /// Replace the status unconditionally (initial load, after a commit).
    pub fn set_status(&mut self, status: GitStatus) {
        self.status = Some(status);
        self.rebuild();
    }

    /// Forget the status (directory change). Panel state is reset too.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn rebuild(&mut self) {
        let mut entries = self
            .status
            .as_ref()
            .map(|s| s.files.clone())
            .unwrap_or_default();
        entries.sort_by(|a, b| locale_cmp(&a.path, &b.path));
        self.staged = (0..entries.len())
            .filter(|&i| status::is_staged(&entries[i]))
            .collect();
        self.unstaged = (0..entries.len())
            .filter(|&i| status::is_working(&entries[i]))
            .collect();
        self.entries = entries;
        self.reconcile_selection();
    }

    /// Every changed row, sorted like the React panel (`localeCompare`).
    pub fn entries(&self) -> &[GitStatusFile] {
        &self.entries
    }

    pub fn staged_entries(&self) -> Vec<&GitStatusFile> {
        self.staged.iter().map(|&i| &self.entries[i]).collect()
    }

    /// "Changes" rows: working-tree changes and untracked files.
    pub fn unstaged_entries(&self) -> Vec<&GitStatusFile> {
        self.unstaged.iter().map(|&i| &self.entries[i]).collect()
    }

    pub fn untracked_entries(&self) -> Vec<&GitStatusFile> {
        self.entries
            .iter()
            .filter(|f| status::is_untracked(f))
            .collect()
    }

    pub fn conflicted_entries(&self) -> Vec<&GitStatusFile> {
        self.entries
            .iter()
            .filter(|f| status::is_conflicted(f))
            .collect()
    }

    fn group_entries(&self, id: GroupId) -> Vec<&GitStatusFile> {
        match id {
            GroupId::Staged => self.staged_entries(),
            GroupId::Unstaged => self.unstaged_entries(),
        }
    }

    /// Non-empty groups in display order (Staged, then Changes). A row
    /// with both staged and working changes is in both.
    pub fn groups(&self) -> Vec<ChangeGroup<'_>> {
        [GroupId::Staged, GroupId::Unstaged]
            .into_iter()
            .map(|id| ChangeGroup {
                id,
                entries: self.group_entries(id),
                collapsed: self.collapsed.contains(&id),
            })
            .filter(|g| !g.entries.is_empty())
            .collect()
    }

    pub fn toggle_group(&mut self, id: GroupId) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
    }

    pub fn counts(&self) -> ChangeCounts {
        let (insertions, deletions) = self
            .status
            .as_ref()
            .and_then(|s| s.diff_stats.as_ref())
            .map(|stats| {
                stats
                    .values()
                    .fold((0, 0), |(i, d), s| (i + s.insertions, d + s.deletions))
            })
            .unwrap_or((0, 0));
        ChangeCounts {
            all: self.entries.len(),
            working: self.unstaged.len(),
            staged: self.staged.len(),
            untracked: self
                .entries
                .iter()
                .filter(|f| status::is_untracked(f))
                .count(),
            conflicted: self
                .entries
                .iter()
                .filter(|f| status::is_conflicted(f))
                .count(),
            insertions,
            deletions,
        }
    }

    pub fn diff_stat(&self, path: &str) -> Option<DiffStat> {
        self.status.as_ref()?.diff_stat(path)
    }

    /// Every distinct changed path (what "Revert all" discards).
    pub fn all_change_paths(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        self.groups()
            .iter()
            .flat_map(|g| g.entries.iter().map(|f| f.path.as_str()))
            .filter(|p| seen.insert(*p))
            .collect()
    }

    /// Clean tree: `Working tree clean` / `All changes have been committed`.
    pub fn empty_state(&self) -> Option<(&'static str, &'static str)> {
        (self.status.is_some() && self.entries.is_empty())
            .then_some((EMPTY_TITLE, EMPTY_DESCRIPTION))
    }

    // -- selection

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// Select a row; ignored unless `path` is in `group`.
    pub fn select(&mut self, path: &str, group: GroupId) -> bool {
        if !self.group_entries(group).iter().any(|f| f.path == path) {
            return false;
        }
        self.selection = Some(Selection {
            path: path.to_owned(),
            group,
        });
        true
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Visible rows in flat-list order (collapsed groups skipped).
    pub fn visible_rows(&self) -> Vec<(GroupId, &GitStatusFile)> {
        self.groups()
            .into_iter()
            .filter(|g| !g.collapsed)
            .flat_map(|g| g.entries.into_iter().map(move |f| (g.id, f)))
            .collect()
    }

    /// Move the selection by `delta` rows (clamped); selects the first or
    /// last row when nothing is selected.
    pub fn select_relative(&mut self, delta: isize) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            self.selection = None;
            return;
        }
        let current = self.selection.as_ref().and_then(|s| {
            rows.iter()
                .position(|(g, f)| *g == s.group && f.path == s.path)
        });
        let last = rows.len() as isize - 1;
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, last),
            None if delta < 0 => last,
            None => 0,
        };
        let (group, file) = rows[next as usize];
        self.selection = Some(Selection {
            path: file.path.clone(),
            group,
        });
    }

    /// After a status change: keep the row if it is still in its group,
    /// follow it to the other group (it was staged or unstaged), else clear.
    fn reconcile_selection(&mut self) {
        let Some(selection) = self.selection.take() else {
            return;
        };
        let in_group = |id: GroupId| {
            self.group_entries(id)
                .iter()
                .any(|f| f.path == selection.path)
        };
        let other = match selection.group {
            GroupId::Staged => GroupId::Unstaged,
            GroupId::Unstaged => GroupId::Staged,
        };
        self.selection = if in_group(selection.group) {
            Some(selection)
        } else if in_group(other) {
            Some(Selection {
                path: selection.path,
                group: other,
            })
        } else {
            None
        };
    }

    // -- stage and unstage

    /// Stage or unstage `paths` (`moveChangePaths`): moves them
    /// optimistically, marks them pending and queues the request. Returns
    /// whether a request was queued (nothing is queued without a status or
    /// paths).
    pub fn request_move(
        &mut self,
        directory: &str,
        paths: &[&str],
        direction: IndexDirection,
    ) -> bool {
        let paths: Vec<&str> = paths
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect();
        let Some(current) = self.status.as_ref() else {
            return false;
        };
        if paths.is_empty() {
            return false;
        }
        let rollback = current.clone();
        if let Some(next) = status::move_paths(current, &paths, direction) {
            self.status = Some(next);
            self.mutation_revision += 1;
            self.rebuild();
        }
        self.moving.extend(paths.iter().map(|p| (*p).to_owned()));
        self.queue.enqueue(
            IndexMutation::new(directory, direction, &paths).with_rollback(Some(rollback)),
        );
        true
    }

    /// The next stage/unstage request to send, if none is running.
    pub fn next_mutation(&mut self) -> Option<IndexMutation> {
        self.queue.start_next()
    }

    /// Report the request from [`Self::next_mutation`]. On failure the
    /// status from before its first move comes back (`restoreStatus`, as
    /// React does). Returns whether more requests are queued. Either way,
    /// refresh status afterwards (`scheduleGitReconcile`): the restored
    /// status is a stand-in until the server answers.
    pub fn finish_mutation(&mut self, mutation: &IndexMutation, ok: bool) -> bool {
        if !ok && let Some(rollback) = mutation.rollback.clone() {
            self.status = Some(rollback);
            self.mutation_revision += 1;
            self.rebuild();
        }
        for path in &mutation.paths {
            self.moving.remove(path);
        }
        self.queue.finish()
    }

    /// Paths with a stage/unstage in flight.
    pub fn is_moving(&self, path: &str) -> bool {
        self.moving.contains(path)
    }

    pub fn has_pending_index_mutation(&self) -> bool {
        !self.moving.is_empty() || self.queue.is_busy()
    }

    // -- revert

    /// Mark paths reverting (`handleRevertPaths`). Refused (false) while a
    /// revert-all runs or any path is already reverting.
    pub fn begin_revert(&mut self, paths: &[&str], all: bool) -> bool {
        if self.reverting_all
            || paths.iter().any(|p| self.reverting.contains(*p))
            || paths.is_empty()
        {
            return false;
        }
        self.reverting.extend(paths.iter().map(|p| (*p).to_owned()));
        self.reverting_all = all;
        true
    }

    pub fn finish_revert(&mut self, paths: &[&str]) {
        for path in paths {
            self.reverting.remove(*path);
        }
        self.reverting_all = false;
    }

    pub fn is_reverting(&self, path: &str) -> bool {
        self.reverting_all || self.reverting.contains(path)
    }

    pub fn is_reverting_all(&self) -> bool {
        self.reverting_all
    }

    /// The per-row revert button.
    pub fn can_revert(&self, path: &str, group: GroupId) -> bool {
        group.shows_revert() && !self.is_reverting(path)
    }

    // -- commit

    pub fn commit_message(&self) -> &str {
        &self.commit_message
    }

    pub fn set_commit_message(&mut self, message: impl Into<String>) {
        self.commit_message = message.into();
    }

    pub fn commit_action(&self) -> Option<CommitAction> {
        self.commit_action
    }

    pub fn set_commit_action(&mut self, action: Option<CommitAction>) {
        self.commit_action = action;
    }

    /// Why a commit cannot start (`handleCommit`'s toasts), or `Ok` with
    /// the paths to send (staged, sorted).
    pub fn commit_paths(&self) -> Result<Vec<String>, &'static str> {
        if self.commit_message.trim().is_empty() {
            return Err(COMMIT_ERROR_NO_MESSAGE);
        }
        let mut paths: Vec<String> = self
            .staged_entries()
            .iter()
            .map(|f| f.path.clone())
            .collect();
        if paths.is_empty() {
            return Err(COMMIT_ERROR_NOTHING_STAGED);
        }
        paths.sort();
        Ok(paths)
    }

    /// Header hint next to "Commit" (only when nothing is staged).
    pub fn commit_hint(&self) -> Option<&'static str> {
        self.staged.is_empty().then_some(COMMIT_HINT_NO_STAGED)
    }

    pub fn commit_button_label(&self) -> &'static str {
        if self.commit_action == Some(CommitAction::Commit) {
            COMMIT_BUTTON_BUSY
        } else {
            COMMIT_BUTTON
        }
    }

    pub fn commit_and_sync_button_label(&self) -> &'static str {
        if self.commit_action == Some(CommitAction::CommitAndPush) {
            COMMIT_AND_SYNC_BUTTON_BUSY
        } else {
            COMMIT_AND_SYNC_BUTTON
        }
    }

    // -- sync, remotes, operations

    pub fn sync_action(&self) -> Option<SyncAction> {
        self.sync_action
    }

    pub fn set_sync_action(&mut self, action: Option<SyncAction>) {
        self.sync_action = action;
    }

    /// Effective remotes (see `branches::effective_remotes`).
    pub fn set_remotes(&mut self, remotes: Vec<GitRemote>) {
        self.remotes = remotes;
    }

    pub fn remotes(&self) -> &[GitRemote] {
        &self.remotes
    }

    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
    }

    pub fn set_operation_action(&mut self, action: Option<OperationAction>) {
        self.operation_action = action;
    }

    pub fn set_stash_running(&mut self, running: bool) {
        self.stash_running = running;
    }

    /// The sync button (`SyncActions` with the header's arguments).
    pub fn sync_view(&self) -> SyncView {
        let status = self.status.as_ref();
        let ahead = status.map_or(0, |s| s.ahead);
        let behind = status.map_or(0, |s| s.behind);
        let has_changes = !self.entries.is_empty();
        let remote = tracking_remote(&self.remotes, status.and_then(GitStatus::tracking)).cloned();
        let blocked = behind > 0 && has_changes;
        let counts = [
            (behind > 0).then(|| format!("↓{behind}")),
            (ahead > 0).then(|| format!("↑{ahead}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        let label = if counts.is_empty() {
            "sync".to_owned()
        } else {
            format!("sync {counts}")
        };
        let upstream_target = status
            .and_then(GitStatus::upstream_comparison)
            .map(|c| format!("{}/{}", c.remote, c.branch));
        let tooltip = if blocked {
            SYNC_BLOCKED.to_owned()
        } else if remote.is_some() {
            let first = if ahead > 0 || behind > 0 {
                format!("Sync Changes ({behind} down, {ahead} up)")
            } else {
                "Sync changes".to_owned()
            };
            match upstream_target {
                Some(target) => format!("{first}. Compared with {target}"),
                None => first,
            }
        } else {
            SYNC_NO_REMOTES.to_owned()
        };
        let idle = status.is_some() && self.sync_action.is_none();
        SyncView {
            counts,
            label,
            tooltip,
            enabled: idle && remote.is_some() && !blocked,
            fetch_enabled: idle && !self.remotes.is_empty(),
            remote,
        }
    }

    /// The merge/rebase banner, when one is in progress.
    pub fn operation_banner(&self) -> Option<OperationBanner> {
        let status = self.status.as_ref()?;
        let merge = status.merge_in_progress().filter(|m| !m.head.is_empty());
        let rebase = status
            .rebase_in_progress()
            .filter(|r| !r.head_name.is_empty() || !r.onto.is_empty());
        let (operation, label) = match (merge, rebase) {
            (Some(_), _) => ("merge", "Merge"),
            (None, Some(_)) => ("rebase", "Rebase"),
            (None, None) => return None,
        };
        let description = if let Some(merge) = merge {
            if merge.message.is_empty() {
                format!("Merging {}", merge.head)
            } else {
                format!("Merging: {}", merge.message)
            }
        } else if let Some(rebase) = rebase {
            if rebase.head_name.is_empty() {
                "Rebase in progress".to_owned()
            } else {
                format!("Rebasing {} onto {}", rebase.head_name, rebase.onto)
            }
        } else {
            String::new()
        };
        let conflicts = self.counts().conflicted;
        let title = match conflicts {
            0 => format!("{label} in progress"),
            1 => format!("{label} in progress: 1 conflict"),
            n => format!("{label} in progress: {n} conflicts"),
        };
        Some(OperationBanner {
            operation,
            title,
            description,
            hint: if conflicts > 0 {
                "Resolve conflicts, then continue the operation."
            } else {
                "All conflicts resolved. Continue to finish the operation."
            },
            has_conflicts: conflicts > 0,
            buttons_enabled: self.operation_action.is_none() && !self.loading,
        })
    }

    /// Files the conflict dialog lists: `U` in either column.
    pub fn conflict_files(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|f| f.index == "U" || f.working_dir == "U")
            .map(|f| f.path.as_str())
            .collect()
    }

    /// Enabled controls.
    pub fn actions(&self) -> GitActions {
        let pending = self.has_pending_index_mutation();
        let can_commit = !self.commit_message.trim().is_empty()
            && !self.staged.is_empty()
            && self.commit_action.is_none()
            && !pending;
        let sync = self.sync_view();
        let banner = self.operation_banner();
        let banner_enabled = banner.as_ref().is_some_and(|b| b.buttons_enabled);
        let has_conflicts = banner.as_ref().is_some_and(|b| b.has_conflicts);
        GitActions {
            commit: can_commit,
            commit_and_sync: can_commit,
            edit_commit_message: self.commit_action.is_none(),
            sync: sync.enabled,
            fetch: sync.fetch_enabled,
            stage_all: !self.unstaged.is_empty(),
            unstage_all: !self.staged.is_empty(),
            revert_all: !self.entries.is_empty() && !self.reverting_all,
            stash: !self.entries.is_empty() && !self.stash_running,
            continue_operation: banner_enabled && !has_conflicts,
            abort_operation: banner_enabled,
            resolve_conflicts: banner_enabled && has_conflicts,
            busy: self.loading || self.sync_action.is_some() || self.commit_action.is_some(),
            pending_index_mutation: pending,
        }
    }

    /// "Stash N files" button text.
    pub fn stash_button_label(&self) -> String {
        format!("Stash {} files", self.entries.len())
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
