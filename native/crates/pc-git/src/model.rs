//! Wire models for `/api/git/*`, matching what
//! `packages/web/server/lib/git/routes.js` and `service.js` send (checked
//! against captured responses in `tests/fixtures/`).
//!
//! Field names follow the wire: mostly camelCase, but status files use
//! `working_dir` and log entries `author_name`/`author_email`.
//!
//! A field that the server sometimes omits and sometimes sends as `null` is
//! a [`Nullable`] so a decode and re-encode gives the same JSON back. Use
//! the accessor methods (`GitStatus::current()`) rather than matching the
//! two layers by hand.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `None`: the field was absent. `Some(None)`: it was `null`.
pub type Nullable<T> = Option<Option<T>>;

/// serde glue for [`Nullable`] fields.
pub(crate) mod nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(deserializer).map(Some)
    }

    pub fn serialize<S, T>(value: &Option<Option<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }
}

fn flatten<T>(value: &Nullable<T>) -> Option<&T> {
    value.as_ref().and_then(Option::as_ref)
}

// ---------------------------------------------------------------- status

/// One row of `status.files`: git's two porcelain columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusFile {
    pub path: String,
    /// Index (staged) column: `M`, `A`, `D`, `R`, `C`, `U`, `?` or `" "`.
    #[serde(default)]
    pub index: String,
    /// Working-tree column, same alphabet.
    #[serde(default)]
    pub working_dir: String,
}

impl GitStatusFile {
    pub fn new(
        path: impl Into<String>,
        index: impl Into<String>,
        working_dir: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            index: index.into(),
            working_dir: working_dir.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffStat {
    pub insertions: u64,
    pub deletions: u64,
}

/// `mergeInProgress`: short `MERGE_HEAD` and the first line of `MERGE_MSG`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitMergeInProgress {
    pub head: String,
    pub message: String,
}

/// `rebaseInProgress`: branch being rebased and the short onto SHA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRebaseInProgress {
    pub head_name: String,
    pub onto: String,
}

/// `upstreamComparison`: the current branch against `upstream/<branch>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRemoteComparison {
    pub remote: String,
    pub branch: String,
    pub ahead: u64,
    pub behind: u64,
}

/// `GET /api/git/status`.
///
/// Two payload shapes share this type:
/// - a repository: `current`, `tracking`, `ahead`, `behind`, `files`,
///   `isClean`, `diffStats` (absent with `mode=light`), `mergeInProgress`,
///   `rebaseInProgress`, `upstreamComparison` (only with an `upstream`
///   remote);
/// - not a repository: `{ isGitRepository: false, files: [], branch: null,
///   ahead: 0, behind: 0 }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    /// Only in the non-repository payload (`false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_git_repository: Option<bool>,
    /// Only in the non-repository payload (`null`).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub branch: Nullable<String>,
    /// Branch name; `"HEAD"` while detached (mid-rebase).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub current: Nullable<String>,
    /// Upstream such as `origin/main`, or `null`.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub tracking: Nullable<String>,
    /// Ahead of the upstream; without one, commits not on the base branch.
    #[serde(default)]
    pub ahead: u64,
    #[serde(default)]
    pub behind: u64,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub upstream_comparison: Nullable<GitRemoteComparison>,
    #[serde(default)]
    pub files: Vec<GitStatusFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_clean: Option<bool>,
    /// Per path, staged plus unstaged lines. Renames are keyed
    /// `old => new`. Absent in light mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stats: Option<BTreeMap<String, DiffStat>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub merge_in_progress: Nullable<GitMergeInProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub rebase_in_progress: Nullable<GitRebaseInProgress>,
    /// Declared by the React type; the server does not send it today.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "nullable")]
    pub attention_reason: Nullable<String>,
}

impl GitStatus {
    /// `false` only for the server's non-repository payload.
    pub fn is_repository(&self) -> bool {
        self.is_git_repository != Some(false)
    }

    pub fn current(&self) -> Option<&str> {
        flatten(&self.current).map(String::as_str)
    }

    pub fn tracking(&self) -> Option<&str> {
        flatten(&self.tracking).map(String::as_str)
    }

    /// Remote part of `tracking` (`origin` for `origin/main`).
    pub fn tracking_remote(&self) -> Option<&str> {
        self.tracking().map(|t| t.split('/').next().unwrap_or(t))
    }

    pub fn upstream_comparison(&self) -> Option<&GitRemoteComparison> {
        flatten(&self.upstream_comparison)
    }

    pub fn merge_in_progress(&self) -> Option<&GitMergeInProgress> {
        flatten(&self.merge_in_progress)
    }

    pub fn rebase_in_progress(&self) -> Option<&GitRebaseInProgress> {
        flatten(&self.rebase_in_progress)
    }

    pub fn diff_stat(&self, path: &str) -> Option<DiffStat> {
        self.diff_stats.as_ref()?.get(path).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckResponse {
    pub is_git_repository: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitInitResult {
    pub created: bool,
}

// ---------------------------------------------------------------- diffs

/// Which change set `GET /api/git/diff` shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitDiffSource {
    /// Index to working tree (`git diff`).
    #[default]
    Unstaged,
    /// HEAD to index (`git diff --cached`).
    Staged,
    /// HEAD to working tree (`git diff HEAD`).
    Head,
}

impl GitDiffSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unstaged => "unstaged",
            Self::Staged => "staged",
            Self::Head => "head",
        }
    }
}

/// `GET /api/git/diff` and `/range-diff`: unified diff text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiffResponse {
    pub diff: String,
}

/// `GET /api/git/file-diff`: both sides of one file. Images come as data
/// URLs, symbolic links as their target text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFileDiffResponse {
    pub original: String,
    pub modified: String,
    pub path: String,
    #[serde(default)]
    pub is_binary: bool,
}

// ---------------------------------------------------------------- branches

/// One entry of `branches.branches` (simple-git `BranchSummaryBranch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchDetails {
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_work_tree: Option<bool>,
    pub name: String,
    /// Short SHA.
    pub commit: String,
    /// Subject of the tip commit.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u64>,
}

/// `GET /api/git/branches`. `all` holds local names and, prefixed
/// `remotes/<remote>/`, remote-tracking branches that still exist (or
/// whose remote did not answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranches {
    pub all: Vec<String>,
    #[serde(default)]
    pub current: String,
    #[serde(default)]
    pub branches: BTreeMap<String, GitBranchDetails>,
    /// Remote name to its default branch; a remote with no answer is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_branches: Option<BTreeMap<String, String>>,
}

/// `POST /api/git/branches` and `PUT /api/git/branches/rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitBranchResult {
    pub success: bool,
    pub branch: String,
}

/// `POST /api/git/checkout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutBranchResponse {
    pub success: bool,
    pub branch: String,
    pub previous_branch: Option<String>,
    pub current_branch: Option<String>,
}

/// Body options of `POST /api/git/checkout`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckoutOptions {
    /// `Some(x)`: fail with 409 `BRANCH_CHANGED` unless the current branch
    /// is `x` (`None` inside means detached). `None`: no check.
    pub expected_current: Option<Option<String>>,
    /// Refuse unless `refs/heads/<branch>` exists.
    pub local_only: bool,
}

/// `{ success }` answers (stage, unstage, revert, fetch, delete branch,
/// abort merge or rebase, checkout commit, reset, remove remote, remove
/// worktree).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSuccess {
    pub success: bool,
}

// ---------------------------------------------------------------- commit

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitSummary {
    pub changes: u64,
    pub insertions: u64,
    pub deletions: u64,
}

/// `POST /api/git/commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitResult {
    pub success: bool,
    /// Full SHA of the new commit.
    pub commit: String,
    pub branch: String,
    pub summary: GitCommitSummary,
}

/// Body of `POST /api/git/commit`. There is no amend option.
///
/// The Git panel sends `files` = the staged paths and `stageFiles: []`,
/// which commits exactly the current index: see [`CommitInput::from_index`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInput {
    pub message: String,
    pub add_all: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_files: Option<Vec<String>>,
}

impl CommitInput {
    /// What `GitView.handleCommit` sends: the trimmed message, the staged
    /// paths sorted, and an empty `stageFiles` (commit from the index only).
    pub fn from_index(message: &str, mut staged_paths: Vec<String>) -> Self {
        staged_paths.sort();
        Self {
            message: message.trim().to_owned(),
            add_all: false,
            files: Some(staged_paths),
            stage_files: Some(Vec::new()),
        }
    }
}

// ---------------------------------------------------------------- remotes

/// `GET /api/git/remotes` (a bare array).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRemote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
}

/// `GET /api/git/remote-url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRemoteUrl {
    pub url: Option<String>,
}

/// One entry of a push result's `pushed` (simple-git `PushResultPushedItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushedRef {
    pub local: String,
    pub remote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_updated: Option<bool>,
}

/// `POST /api/git/push`. A plain `git push` answers `pushed: []` and
/// `ref: null`; a push with a remote and branch reports what moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitPushResult {
    pub success: bool,
    #[serde(default)]
    pub pushed: Vec<GitPushedRef>,
    /// Remote URL or path (the directory for a plain push).
    #[serde(default)]
    pub repo: String,
    /// simple-git's `ref` (`{ local }` or `null`); kept as sent.
    #[serde(rename = "ref", default)]
    pub git_ref: serde_json::Value,
}

/// Body of `POST /api/git/push`. All empty: `git push`, publishing the
/// branch to `origin` (or the first remote) when it has no upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Extra git flags, e.g. `["--set-upstream"]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
}

/// Per-file line counts in a pull result. simple-git sends a map; the
/// React type claims a number, so both decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LineCounts {
    PerFile(BTreeMap<String, u64>),
    Total(u64),
}

impl Default for LineCounts {
    fn default() -> Self {
        Self::PerFile(BTreeMap::new())
    }
}

impl LineCounts {
    pub fn total(&self) -> u64 {
        match self {
            Self::PerFile(map) => map.values().sum(),
            Self::Total(n) => *n,
        }
    }
}

/// `POST /api/git/pull`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitPullResult {
    pub success: bool,
    pub summary: GitCommitSummary,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub insertions: LineCounts,
    #[serde(default)]
    pub deletions: LineCounts,
}

/// Body of `POST /api/git/pull`. The panel sends the remote, the tracked
/// branch on that remote, and `rebase: true`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebase: Option<bool>,
}

/// Body of `POST /api/git/fetch` (answers [`GitSuccess`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

// Stash, log, merge/rebase and worktree types live in `model_history.rs`.
pub use crate::model_history::*;
