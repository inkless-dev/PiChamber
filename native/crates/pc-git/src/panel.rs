//! Panel vocabulary: the two change groups, counts, change scopes, running
//! actions, enabled-action flags and the sync/banner view structs that
//! [`crate::GitStatusModel`] derives.

use crate::model::{GitRemote, GitStatusFile};
use crate::status::IndexDirection;
use crate::strings::file_count_label;

// ---------------------------------------------------------------- groups

/// The two change sections, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupId {
    /// "Staged": rows with an index change.
    Staged,
    /// "Changes": rows with a working-tree change, untracked included.
    Unstaged,
}

impl GroupId {
    /// `staged` / `unstaged`, the React ids.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Staged => "Staged",
            Self::Unstaged => "Changes",
        }
    }

    /// What the row and header buttons do.
    pub fn direction(self) -> IndexDirection {
        match self {
            Self::Staged => IndexDirection::Unstage,
            Self::Unstaged => IndexDirection::Stage,
        }
    }

    /// `-` unstages, `+` stages.
    pub fn action_symbol(self) -> char {
        match self {
            Self::Staged => '-',
            Self::Unstaged => '+',
        }
    }

    pub fn action_all_label(self) -> &'static str {
        match self {
            Self::Staged => "Unstage all changes",
            Self::Unstaged => "Stage all changes",
        }
    }

    /// `Stage <path>` / `Unstage <path>`.
    pub fn action_label(self, path: &str) -> String {
        match self {
            Self::Staged => format!("Unstage {path}"),
            Self::Unstaged => format!("Stage {path}"),
        }
    }

    /// Folder row button: `Stage all changes in <dir>`.
    pub fn directory_action_label(self, directory: &str) -> String {
        match self {
            Self::Staged => format!("Unstage all changes in {directory}"),
            Self::Unstaged => format!("Stage all changes in {directory}"),
        }
    }

    /// The staged group hides per-row revert.
    pub fn shows_revert(self) -> bool {
        self == Self::Unstaged
    }

    /// The staged group is marked "ready to commit".
    pub fn accent(self) -> bool {
        self == Self::Staged
    }

    /// Diffs for this group's rows: the staged side or the working tree.
    pub fn staged_diff(self) -> bool {
        self == Self::Staged
    }
}

/// One visible section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeGroup<'a> {
    pub id: GroupId,
    pub entries: Vec<&'a GitStatusFile>,
    pub collapsed: bool,
}

impl ChangeGroup<'_> {
    pub fn paths(&self) -> Vec<&str> {
        self.entries.iter().map(|f| f.path.as_str()).collect()
    }
}

/// Header and empty-state counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    /// Changed files (`allCount`).
    pub all: usize,
    /// "Changes" rows (`workingCount`), untracked included.
    pub working: usize,
    pub staged: usize,
    pub untracked: usize,
    /// `conflictCount`: `U` in either column, `AA` or `DD`.
    pub conflicted: usize,
    /// Sums over `diffStats` (zero in light mode).
    pub insertions: u64,
    pub deletions: u64,
}

/// The change-scope selector's scopes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChangeScope {
    #[default]
    All,
    Working,
    Staged,
    Turn,
    Branch,
}

impl ChangeScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Working => "Changed",
            Self::Staged => "Staged",
            Self::Turn => "Last turn",
            Self::Branch => "Branch",
        }
    }
}

/// The selector button text: `Changed 3 files`, or with one file focused,
/// `Changed · name.ts`. `turn` and `branch` counts come from the diff view.
pub fn scope_button_text(
    scope: ChangeScope,
    counts: &ChangeCounts,
    turn_count: usize,
    branch_count: usize,
    focused_file: Option<&str>,
) -> String {
    if let Some(path) = focused_file {
        let name = path.rsplit('/').next().unwrap_or(path);
        return format!("{} · {name}", scope.label());
    }
    let count = match scope {
        ChangeScope::All => counts.all,
        ChangeScope::Working => counts.working,
        ChangeScope::Staged => counts.staged,
        ChangeScope::Turn => turn_count,
        ChangeScope::Branch => branch_count,
    };
    format!("{} {}", scope.label(), file_count_label(count))
}

// ---------------------------------------------------------------- actions

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitAction {
    Commit,
    CommitAndPush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncAction {
    Fetch,
    Pull,
    Push,
    Sync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationAction {
    Continue,
    Abort,
}

/// Which controls are enabled right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitActions {
    pub commit: bool,
    /// Same rule as `commit` (`canCommit`).
    pub commit_and_sync: bool,
    pub edit_commit_message: bool,
    /// The sync button.
    pub sync: bool,
    /// "Fetch from `<remote>`" entries.
    pub fetch: bool,
    pub stage_all: bool,
    pub unstage_all: bool,
    pub revert_all: bool,
    /// "Stash N files" in the stashes dialog.
    pub stash: bool,
    pub continue_operation: bool,
    pub abort_operation: bool,
    pub resolve_conflicts: bool,
    /// `isBusy`: loading, syncing or committing.
    pub busy: bool,
    /// `hasPendingIndexMutation`.
    pub pending_index_mutation: bool,
}

/// The sync button's text and state (`SyncActions`, icon-only header form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncView {
    /// `↓2 ↑1`; empty when nothing to move.
    pub counts: String,
    /// `sync ↓2 ↑1` (the labelled variant).
    pub label: String,
    pub tooltip: String,
    pub enabled: bool,
    pub fetch_enabled: bool,
    /// Where sync goes: the tracking remote, else the first.
    pub remote: Option<GitRemote>,
}

/// Merge or rebase banner (`InProgressOperationBanner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationBanner {
    /// `merge` or `rebase`.
    pub operation: &'static str,
    pub title: String,
    pub description: String,
    pub hint: &'static str,
    /// Conflicts left: show "Resolve with AI"; none: show "Continue".
    pub has_conflicts: bool,
    pub buttons_enabled: bool,
}

/// A selected row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub path: String,
    pub group: GroupId,
}

/// Taken when a status fetch starts; see [`crate::GitStatusModel::apply_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusTicket(pub(crate) u64);
