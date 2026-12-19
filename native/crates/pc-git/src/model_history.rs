//! Wire models for stash, history, merge/rebase and worktree routes; see
//! [`crate::model`] for conventions. Re-exported from `model`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{Nullable, nullable};

// ---------------------------------------------------------------- stash

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashEntry {
    /// `stash@{N}`.
    #[serde(rename = "ref")]
    pub stash_ref: String,
    /// `On <branch>: <message>`.
    pub message: String,
    /// git's `%cr`, e.g. `2 hours ago`.
    pub relative_time: String,
    pub hash: String,
}

/// `GET /api/git/stashes`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStashList {
    pub stashes: Vec<GitStashEntry>,
}

/// `POST /api/git/stashes/file-counts`. A ref git could not show counts 0.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStashFileCounts {
    pub counts: BTreeMap<String, u64>,
}

/// `POST /api/git/stash` (always `--include-untracked`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStashPushResult {
    pub success: bool,
    /// `false` when git had no local changes to save.
    pub created: bool,
    /// The message used (a timestamped default when none was given).
    pub message: String,
    pub output: String,
}

/// `POST /api/git/stash/{apply,pop,drop}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStashRefResult {
    pub success: bool,
    #[serde(rename = "ref")]
    pub stash_ref: String,
}

// ---------------------------------------------------------------- log

/// One commit of `GET /api/git/log`. `date` is ISO 8601 for the plain log
/// and git's `--date=iso` (`2026-12-19 10:55:40 -0600`) with `all=true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLogEntry {
    pub hash: String,
    pub date: String,
    /// Subject line.
    pub message: String,
    /// `%D` decorations, e.g. `HEAD -> main, origin/main`.
    #[serde(default)]
    pub refs: String,
    #[serde(default)]
    pub body: String,
    #[serde(rename = "author_name")]
    pub author_name: String,
    #[serde(rename = "author_email")]
    pub author_email: String,
    #[serde(default)]
    pub files_changed: u64,
    #[serde(default)]
    pub insertions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub parents: Vec<String>,
}

/// `GET /api/git/log`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitLogResponse {
    pub all: Vec<GitLogEntry>,
    pub latest: Option<GitLogEntry>,
    pub total: u64,
}

/// Query of `GET /api/git/log`. The server defaults `maxCount` to 50; the
/// panel asks for 25.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitLogOptions {
    pub max_count: Option<u32>,
    /// Base ref (`from..to`); falls back to `origin/<from>` server-side.
    pub from: Option<String>,
    pub to: Option<String>,
    pub file: Option<String>,
    /// Every ref, topo-ordered, for the graph view.
    pub all: bool,
}

/// One file of `GET /api/git/commit-files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileEntry {
    /// Renames keep git's `old => new` / `{a => b}` form.
    pub path: String,
    pub insertions: u64,
    pub deletions: u64,
    pub is_binary: bool,
    /// `A`, `M`, `D`, `R` or `C`.
    pub change_type: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitFilesResponse {
    pub files: Vec<CommitFileEntry>,
}

/// `GET /api/git/commit-file-diff`. Missing sides are empty strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileDiffResponse {
    pub original: String,
    pub modified: String,
    pub is_binary: bool,
}

/// `POST /api/git/commit-summaries`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitSummaries {
    #[serde(default)]
    pub commits: Vec<GitCommitSummaryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitSummaryEntry {
    pub sha: String,
    pub short: String,
    pub subject: String,
}

// ---------------------------------------------------------------- merge/rebase

/// Merge, rebase, cherry-pick, revert-commit and their continue routes.
/// Conflicts are a 200 with `success: false, conflict: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOperationResult {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_files: Option<Vec<String>>,
}

impl GitOperationResult {
    pub fn has_conflict(&self) -> bool {
        self.conflict == Some(true)
    }
}

/// `GET /api/git/conflict-details`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeConflictDetails {
    /// `git status --porcelain`, trimmed.
    pub status_porcelain: String,
    pub unmerged_files: Vec<String>,
    /// `git diff`, trimmed.
    pub diff: String,
    /// `MERGE_HEAD: <sha>\n<MERGE_MSG>` or `REBASE_HEAD: <sha>`.
    pub head_info: String,
    /// `merge` or `rebase` (`merge` when neither is in progress).
    pub operation: String,
}

/// `mode` of `POST /api/git/reset-to-commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

/// `scope` of `POST /api/git/revert`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RevertScope {
    /// Staged and working-tree changes (server default).
    #[default]
    All,
    /// Working-tree changes only.
    Working,
}

/// `action` of `POST /api/git/apply-hunk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HunkAction {
    /// `git apply --cached`.
    Stage,
    /// `git apply --cached --reverse`.
    Unstage,
    /// `git apply --reverse` in the working tree.
    Discard,
}

// ---------------------------------------------------------------- worktrees

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktree {
    pub head: String,
    /// Folder name.
    pub name: String,
    /// Short branch name, or `null` when detached.
    pub branch: Option<String>,
    pub path: String,
    pub is_primary: bool,
    pub detached: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// `GET /api/git/worktrees`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeList {
    pub worktrees: Vec<GitWorktree>,
}

/// `GET /api/git/worktrees/bootstrap-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeBootstrapStatus {
    /// `pending`, `ready` or `failed`.
    pub status: String,
    /// `directory-created`, `git-ready` or `setup-ready`; older servers omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub error: Nullable<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<u64>,
}

/// Body of `POST /api/git/worktrees` and `/worktrees/validate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum GitWorktreeCreateInput {
    New {
        #[serde(rename = "startRef")]
        start_ref: String,
        #[serde(
            rename = "worktreeName",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        worktree_name: Option<String>,
        #[serde(
            rename = "branchName",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        branch_name: Option<String>,
        #[serde(
            rename = "returnAfterDirectoryCreated",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        return_after_directory_created: Option<bool>,
    },
    Existing {
        #[serde(rename = "existingBranch")]
        existing_branch: String,
        #[serde(
            rename = "worktreeName",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        worktree_name: Option<String>,
        #[serde(
            rename = "branchName",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        branch_name: Option<String>,
        #[serde(
            rename = "returnAfterDirectoryCreated",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        return_after_directory_created: Option<bool>,
    },
}

/// `POST /api/git/worktrees` (201).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeCreateResult {
    pub head: String,
    pub name: String,
    pub branch: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_created: Option<bool>,
    pub bootstrap_status: GitWorktreeBootstrapStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeValidationError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeResolved {
    pub mode: String,
    pub local_branch: Option<String>,
}

/// `POST /api/git/worktrees/validate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeValidationResult {
    pub ok: bool,
    #[serde(default)]
    pub errors: Vec<GitWorktreeValidationError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<GitWorktreeResolved>,
}

/// `GET /api/git/primary-root` and `/toplevel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRoot {
    pub root: String,
}
