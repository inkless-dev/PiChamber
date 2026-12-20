//! Blocking, UI-free ports of the Git view's network handlers
//! (`GitView.tsx` `handleSyncAction`, `handleCommit`, `handleRevertFile`
//! and `diff/MultiFileDiffEntry.tsx` `handleFileAction`).
//!
//! Each function does the API calls and returns the toasts React would
//! show. Callers own the busy flags and refresh status, branches and the log
//! afterwards (the `refresh` flags say whether React does).
//!
//! Errors become toast text like React's `err.message`: a server message
//! when there is one, otherwise the fallback text.

use pc_client::ClientError;

use crate::api::{GitApi, GitHistoryApi};
use crate::model::{
    CommitInput, FetchOptions, GitPushResult, GitRemote, PullOptions, PushOptions, RevertScope,
};
use crate::panel::SyncAction;
use crate::strings::*;
use crate::view::GitStatusModel;

/// Toast level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Warning,
    Error,
}

/// One toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
    /// The line under the title.
    pub detail: Option<String>,
}

impl Toast {
    pub fn success(text: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Success,
            text: text.into(),
            detail: None,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Error,
            text: text.into(),
            detail: None,
        }
    }
}

/// Text of a failed call (`err instanceof Error ? err.message : fallback`).
pub fn error_text(error: &ClientError, fallback: &str) -> String {
    match error {
        ClientError::Server { message, .. } => match message.as_deref() {
            Some(m) if !m.is_empty() => m.to_owned(),
            _ => fallback.to_owned(),
        },
        ClientError::Invalid(text) if !text.is_empty() => text.clone(),
        other => other.to_string(),
    }
}

/// Branch to pull: `tracking` minus the `<remote>/` prefix, if it has it.
fn tracked_branch(tracking: Option<&str>, remote: &str) -> Option<String> {
    tracking?
        .strip_prefix(&format!("{remote}/"))
        .map(str::to_owned)
}

fn pull_options(remote: &GitRemote, tracking: Option<&str>) -> PullOptions {
    PullOptions {
        remote: Some(remote.name.clone()),
        branch: tracked_branch(tracking, &remote.name),
        rebase: Some(true),
    }
}

/// `getPushedRemoteName`: the pushed ref's remote, else the tracking
/// remote, else `origin`, else the first remote, else `origin`.
fn pushed_remote_name(
    result: Option<&GitPushResult>,
    tracking: Option<&str>,
    remotes: &[GitRemote],
) -> String {
    let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    result
        .and_then(|r| r.pushed.first())
        .and_then(|p| non_empty(&p.remote))
        .or_else(|| tracking.and_then(|t| non_empty(t.split('/').next().unwrap_or(t))))
        .or_else(|| {
            remotes
                .iter()
                .find(|r| r.name == "origin")
                .map(|r| r.name.clone())
        })
        .or_else(|| remotes.first().map(|r| r.name.clone()))
        .unwrap_or_else(|| "origin".to_owned())
}

/// Outcome of a sync-menu action that did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    /// Success toast; refresh status, branches and the log.
    Done(String),
    /// Error toast with no refresh: a sync that is behind with local
    /// changes ([`SYNC_BLOCKED`]).
    Blocked(String),
}

/// `handleSyncAction`. `remote` is the chosen remote (needed for fetch,
/// pull and sync); `tracking` and `remotes` come from the status the
/// panel shows. `Err` is the error toast text (refresh does not happen).
pub fn run_sync<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    action: SyncAction,
    remote: Option<&GitRemote>,
    tracking: Option<&str>,
    remotes: &[GitRemote],
) -> Result<SyncOutcome, String> {
    let fallback = match action {
        SyncAction::Sync => SYNC_FAILED,
        SyncAction::Pull => PULL_FAILED,
        SyncAction::Fetch => FETCH_FAILED,
        SyncAction::Push => PUSH_FAILED,
    };
    sync_inner(api, directory, action, remote, tracking, remotes).map_err(|e| match e {
        SyncError::Fixed(text) => text,
        SyncError::Call(error) => error_text(&error, fallback),
    })
}

/// A thrown `Error` with fixed text, or a failed call.
enum SyncError {
    Fixed(String),
    Call(ClientError),
}

impl From<ClientError> for SyncError {
    fn from(error: ClientError) -> Self {
        Self::Call(error)
    }
}

fn sync_inner<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    action: SyncAction,
    remote: Option<&GitRemote>,
    tracking: Option<&str>,
    remotes: &[GitRemote],
) -> Result<SyncOutcome, SyncError> {
    let need = |text: &str| remote.ok_or_else(|| SyncError::Fixed(text.to_owned()));
    match action {
        SyncAction::Fetch => {
            let remote = need(NO_REMOTE_FOR_FETCH)?;
            api.git_fetch(directory, &fetch_options(remote))?;
            Ok(SyncOutcome::Done(fetched_message(&remote.name)))
        }
        SyncAction::Pull => {
            let remote = need(NO_REMOTE_FOR_PULL)?;
            let result = api.git_pull(directory, &pull_options(remote, tracking))?;
            Ok(SyncOutcome::Done(pulled_message(
                result.files.len(),
                &remote.name,
            )))
        }
        SyncAction::Push => {
            let result = api.git_push(directory, &PushOptions::default())?;
            Ok(SyncOutcome::Done(pushed_message(&pushed_remote_name(
                Some(&result),
                tracking,
                remotes,
            ))))
        }
        SyncAction::Sync => {
            let remote = need(NO_REMOTE_FOR_SYNC)?;
            let mut pulled = 0usize;
            let mut pushed = false;
            api.git_fetch(directory, &fetch_options(remote))?;
            let after_fetch = api.git_status(directory, false)?;
            if after_fetch.behind > 0 {
                if !after_fetch.files.is_empty() {
                    return Ok(SyncOutcome::Blocked(SYNC_BLOCKED.to_owned()));
                }
                let result = api.git_pull(directory, &pull_options(remote, tracking))?;
                pulled = result.files.len();
            }
            let after_pull = api.git_status(directory, false)?;
            if after_pull.ahead > 0 {
                api.git_push(directory, &PushOptions::default())?;
                pushed = true;
            }
            Ok(SyncOutcome::Done(sync_outcome_message(
                pulled,
                pushed,
                &remote.name,
            )))
        }
    }
}

fn fetch_options(remote: &GitRemote) -> FetchOptions {
    FetchOptions {
        remote: Some(remote.name.clone()),
        branch: None,
    }
}

/// What a commit attempt shows and needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommitReport {
    /// Toasts in order.
    pub toasts: Vec<Toast>,
    /// The commit was created: clear the message, bump the index revision,
    /// refresh status/branches/log.
    pub committed: bool,
    /// Commit & sync finished with a push toast (React fires the
    /// fireworks on non-mobile chrome).
    pub celebrate: bool,
}

/// `handleCommit`. Takes the message and staged paths from `model`
/// ([`GitStatusModel::commit_paths`]); `push_after` is "Commit & sync".
/// `tracking`, `remotes` are the pre-commit status values React reads.
pub fn run_commit<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    model: &GitStatusModel,
    push_after: bool,
    tracking: Option<&str>,
    remotes: &[GitRemote],
) -> CommitReport {
    let mut report = CommitReport::default();
    let paths = match model.commit_paths() {
        Ok(paths) => paths,
        Err(text) => {
            report.toasts.push(Toast::error(text));
            return report;
        }
    };
    let input = CommitInput::from_index(model.commit_message(), paths);
    if let Err(e) = api.git_commit(directory, &input) {
        report
            .toasts
            .push(Toast::error(error_text(&e, COMMIT_FAILED)));
        return report;
    }
    report.committed = true;
    report.toasts.push(Toast::success(COMMIT_CREATED));
    if !push_after {
        return report;
    }
    match commit_and_push(api, directory, tracking, remotes) {
        Ok(CommitPush::Pushed(text)) => {
            report.toasts.push(Toast::success(text));
            report.celebrate = true;
        }
        Ok(CommitPush::Blocked) => report.toasts.push(Toast::error(SYNC_BLOCKED)),
        Err(text) => report.toasts.push(Toast::error(text)),
    }
    report
}

enum CommitPush {
    Pushed(String),
    Blocked,
}

/// The "Commit & sync" half: fetch, pull when behind, push when ahead.
/// The toast says "Pushed to" even when nothing was ahead, as React does.
fn commit_and_push<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    tracking: Option<&str>,
    remotes: &[GitRemote],
) -> Result<CommitPush, String> {
    let tracking_remote = tracking.map(|t| t.split('/').next().unwrap_or(t));
    let remote = remotes
        .iter()
        .find(|r| Some(r.name.as_str()) == tracking_remote)
        .or_else(|| remotes.first())
        .ok_or_else(|| NO_REMOTE_AVAILABLE.to_owned())?;
    let err = |e: ClientError| error_text(&e, COMMIT_FAILED);
    api.git_fetch(directory, &fetch_options(remote))
        .map_err(err)?;
    let after_fetch = api.git_status(directory, false).map_err(err)?;
    if after_fetch.behind > 0 {
        if !after_fetch.files.is_empty() {
            return Ok(CommitPush::Blocked);
        }
        api.git_pull(directory, &pull_options(remote, tracking))
            .map_err(err)?;
    }
    let after_pull = api.git_status(directory, false).map_err(err)?;
    let result = if after_pull.ahead > 0 {
        Some(
            api.git_push(directory, &PushOptions::default())
                .map_err(err)?,
        )
    } else {
        None
    };
    Ok(CommitPush::Pushed(pushed_message(&pushed_remote_name(
        result.as_ref(),
        tracking,
        remotes,
    ))))
}

/// The stacked diff's per-file buttons (`FileDiffAction`; `Discard` is
/// the "Revert" button).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    Stage,
    Unstage,
    Discard,
}

/// `MultiFileDiffEntry.handleFileAction`: `Ok` means refetch the diff and
/// the status; `Err` is the error toast. Revert uses the working scope.
pub fn run_file_action<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    path: &str,
    action: FileAction,
) -> Result<(), String> {
    let (result, fallback) = match action {
        FileAction::Stage => (api.git_stage(directory, &[path]), STAGE_FAILED),
        FileAction::Unstage => (api.git_unstage(directory, &[path]), UNSTAGE_FAILED),
        FileAction::Discard => (
            api.git_revert_file(directory, path, RevertScope::Working),
            REVERT_FAILED,
        ),
    };
    result.map(|_| ()).map_err(|e| error_text(&e, fallback))
}

/// `GitView.handleCheckoutBranch`: a remote branch is checked out by its name without
/// `remotes/`. `None` when it is already the current branch (nothing to do); otherwise the
/// success or error toast text. Refresh status, branches and the log either way.
pub fn checkout_branch<A: GitHistoryApi>(
    api: &A,
    directory: &str,
    branch: &str,
    current: Option<&str>,
) -> Option<Result<String, String>> {
    let normalized = branch.strip_prefix("remotes/").unwrap_or(branch);
    if current == Some(normalized) {
        return None;
    }
    Some(
        api.git_checkout(directory, normalized, &Default::default())
            .map(|_| format!("Checked out {normalized}"))
            .map_err(|e| error_text(&e, &format!("Failed to checkout {normalized}"))),
    )
}

/// `GitView.handleCreateBranch`: create `name` from the current branch (else `HEAD`), check
/// it out, then push it with `--set-upstream` to `remote` (default `origin`). A failed push
/// leaves the branch and warns. `Err` is the error toast (create or checkout failed).
pub fn create_branch<A: GitHistoryApi>(
    api: &A,
    directory: &str,
    name: &str,
    current: Option<&str>,
    remote: Option<&str>,
) -> Result<Vec<Toast>, String> {
    let fail = |e: ClientError| error_text(&e, "Failed to create branch");
    api.git_create_branch(directory, name, Some(current.unwrap_or("HEAD")))
        .map_err(fail)?;
    let mut toasts = vec![Toast::success(format!("Created branch {name}"))];
    api.git_checkout(directory, name, &Default::default())
        .map_err(fail)?;
    let remote = remote.unwrap_or("origin");
    let pushed = api.git_push(
        directory,
        &PushOptions {
            remote: Some(remote.to_owned()),
            branch: Some(name.to_owned()),
            options: Some(vec!["--set-upstream".to_owned()]),
        },
    );
    match pushed {
        Ok(_) => toasts.push(Toast::success(format!(
            "Set upstream for {name} to {remote}"
        ))),
        Err(e) => toasts.push(Toast {
            kind: ToastKind::Warning,
            text: "Branch created locally, but failed to set upstream.".to_owned(),
            detail: Some(format!(
                "Upstream setup failed: {}",
                error_text(&e, &format!("Unable to push new branch to {remote}."))
            )),
        }),
    }
    Ok(toasts)
}

/// A Graph row's action on its commit (`HistoryCommitRow`'s `PendingAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitAction {
    Checkout,
    CherryPick,
    Revert,
    Merge,
    Rebase,
    Reset(crate::model::ResetMode),
}

impl CommitAction {
    /// `PENDING_ACTION_CONFIRM_MESSAGES`.
    pub fn confirm_message(self) -> &'static str {
        use crate::model::ResetMode;
        match self {
            Self::Checkout => "Check out this commit as detached HEAD?",
            Self::CherryPick => "Cherry-pick this commit onto the current branch?",
            Self::Revert => "Stage a revert of this commit?",
            Self::Merge => "Merge this commit into the current branch?",
            Self::Rebase => "Rebase current branch onto this commit?",
            Self::Reset(ResetMode::Soft) => "Soft reset — HEAD moves, staged changes preserved.",
            Self::Reset(ResetMode::Mixed) => "Mixed reset — HEAD moves, changes unstaged.",
            Self::Reset(ResetMode::Hard) => {
                "Hard reset — HEAD moves, all uncommitted changes permanently discarded."
            }
        }
    }

    fn operation(self) -> &'static str {
        match self {
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::Checkout | Self::Reset(_) => "operation",
        }
    }
}

/// Run a confirmed Graph action (`confirmPendingAction`). Returns the toasts; refresh the
/// status, branches and log afterwards either way (`onActionSuccess`). A hard reset is
/// forced, as the user already confirmed. A conflict is reported as a warning listing the
/// files (React opens its conflict dialog instead).
pub fn run_commit_action<A: GitHistoryApi>(
    api: &A,
    directory: &str,
    hash: &str,
    action: CommitAction,
) -> Vec<Toast> {
    let fail = |e: ClientError| vec![Toast::error(error_text(&e, "Operation failed"))];
    let outcome = match action {
        CommitAction::Checkout => {
            return match api.git_checkout_commit(directory, hash) {
                Ok(_) => vec![Toast::success("Checked out (detached HEAD)")],
                Err(e) => fail(e),
            };
        }
        CommitAction::Reset(mode) => {
            let force = mode == crate::model::ResetMode::Hard;
            return match api.git_reset_to_commit(directory, hash, mode, force) {
                Ok(_) => Vec::new(),
                Err(e) => fail(e),
            };
        }
        CommitAction::CherryPick => api.git_cherry_pick(directory, hash),
        CommitAction::Revert => api.git_revert_commit(directory, hash),
        CommitAction::Merge => api.git_merge(directory, hash),
        CommitAction::Rebase => api.git_rebase(directory, hash),
    };
    match outcome {
        Ok(result) if result.has_conflict() => {
            let files = result.conflict_files.unwrap_or_default();
            vec![Toast {
                kind: ToastKind::Warning,
                text: format!("Conflicts during {}", action.operation()),
                detail: (!files.is_empty()).then(|| files.join("\n")),
            }]
        }
        Ok(_) => Vec::new(),
        Err(e) => fail(e),
    }
}

/// `BranchSelector`'s `sanitizeBranchNameInput`: spaces and unsupported characters become
/// `-`, runs of `-` and `/` collapse, and none are left at either end.
pub fn sanitize_branch_name(value: &str) -> String {
    let mut out = String::new();
    for c in value.trim().chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-') {
            c
        } else {
            '-'
        };
        out.push(c);
    }
    let mut s = out;
    loop {
        let next = s
            .replace("--", "-")
            .replace("//", "/")
            .replace("/-", "/")
            .replace("-/", "/");
        if next == s {
            break;
        }
        s = next;
    }
    s.trim_matches(|c| c == '-' || c == '/').to_owned()
}

/// `GitView.handleRevertFile` (a row's revert button): success toast text
/// `Reverted <path>` (refresh status after), or the error toast text.
pub fn revert_file<A: GitApi + GitHistoryApi>(
    api: &A,
    directory: &str,
    path: &str,
) -> Result<String, String> {
    api.git_revert_file(directory, path, RevertScope::Working)
        .map(|_| reverted_file_message(path))
        .map_err(|e| error_text(&e, REVERT_FAILED))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;
    use crate::api::{DiffQuery, RangeDiffQuery};
    use crate::model::*;

    struct Fake {
        calls: RefCell<Vec<String>>,
        statuses: RefCell<VecDeque<GitStatus>>,
        pull_files: usize,
        fail_on: Option<&'static str>,
    }

    impl Fake {
        fn new(statuses: Vec<GitStatus>) -> Self {
            Self {
                calls: RefCell::default(),
                statuses: RefCell::new(statuses.into()),
                pull_files: 0,
                fail_on: None,
            }
        }

        fn log(&self, call: &str) -> Result<(), ClientError> {
            self.calls.borrow_mut().push(call.to_owned());
            if self.fail_on == Some(call.split(' ').next().unwrap()) {
                return Err(ClientError::Server {
                    status: 500,
                    code: None,
                    message: Some("boom".into()),
                    reason: None,
                    messages: None,
                    retry_after: None,
                    locked: false,
                });
            }
            Ok(())
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    const OK: GitSuccess = GitSuccess { success: true };

    impl GitApi for Fake {
        fn git_check(&self, _: &str) -> Result<bool, ClientError> {
            unimplemented!()
        }
        fn git_init(&self, _: &str) -> Result<GitInitResult, ClientError> {
            unimplemented!()
        }
        fn git_status(&self, _: &str, _: bool) -> Result<GitStatus, ClientError> {
            self.log("status")?;
            let mut queue = self.statuses.borrow_mut();
            Ok(if queue.len() > 1 {
                queue.pop_front().unwrap()
            } else {
                queue.front().cloned().unwrap_or_default()
            })
        }
        fn git_primary_root(&self, _: &str) -> Result<GitRoot, ClientError> {
            unimplemented!()
        }
        fn git_toplevel(&self, _: &str) -> Result<GitRoot, ClientError> {
            unimplemented!()
        }
        fn git_diff(&self, _: &str, _: &DiffQuery) -> Result<GitDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_range_diff(
            &self,
            _: &str,
            _: &RangeDiffQuery,
        ) -> Result<GitDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_file_diff(
            &self,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<GitFileDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_stage(&self, _: &str, paths: &[&str]) -> Result<GitSuccess, ClientError> {
            self.log(&format!("stage {}", paths.join(",")))?;
            Ok(OK)
        }
        fn git_unstage(&self, _: &str, paths: &[&str]) -> Result<GitSuccess, ClientError> {
            self.log(&format!("unstage {}", paths.join(",")))?;
            Ok(OK)
        }
        fn git_revert_file(
            &self,
            _: &str,
            path: &str,
            scope: RevertScope,
        ) -> Result<GitSuccess, ClientError> {
            self.log(&format!("revert {path} {scope:?}"))?;
            Ok(OK)
        }
        fn git_apply_hunk(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: HunkAction,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_commit_summaries(
            &self,
            _: &str,
            _: &[&str],
        ) -> Result<GitCommitSummaries, ClientError> {
            unimplemented!()
        }
        fn git_worktrees(&self, _: &str) -> Result<Vec<GitWorktree>, ClientError> {
            unimplemented!()
        }
        fn git_worktree_validate(
            &self,
            _: &str,
            _: &GitWorktreeCreateInput,
        ) -> Result<GitWorktreeValidationResult, ClientError> {
            unimplemented!()
        }
        fn git_worktree_create(
            &self,
            _: &str,
            _: &GitWorktreeCreateInput,
        ) -> Result<GitWorktreeCreateResult, ClientError> {
            unimplemented!()
        }
        fn git_worktree_remove(
            &self,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_worktree_bootstrap_status(
            &self,
            _: &str,
        ) -> Result<GitWorktreeBootstrapStatus, ClientError> {
            unimplemented!()
        }
    }

    impl GitHistoryApi for Fake {
        fn git_commit(&self, _: &str, input: &CommitInput) -> Result<GitCommitResult, ClientError> {
            self.log(&format!(
                "commit {} [{}]",
                input.message,
                input.files.clone().unwrap_or_default().join(",")
            ))?;
            Ok(GitCommitResult {
                success: true,
                commit: "abc".into(),
                branch: "main".into(),
                summary: GitCommitSummary::default(),
            })
        }
        fn git_branches(&self, _: &str) -> Result<GitBranches, ClientError> {
            unimplemented!()
        }
        fn git_create_branch(
            &self,
            _: &str,
            name: &str,
            start: Option<&str>,
        ) -> Result<GitBranchResult, ClientError> {
            self.log(&format!("create {name} {}", start.unwrap_or("-")))?;
            Ok(GitBranchResult {
                success: true,
                branch: name.to_owned(),
            })
        }
        fn git_rename_branch(
            &self,
            _: &str,
            _: &str,
            _: &str,
        ) -> Result<GitBranchResult, ClientError> {
            unimplemented!()
        }
        fn git_delete_branch(&self, _: &str, _: &str, _: bool) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_delete_remote_branch(
            &self,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_checkout(
            &self,
            _: &str,
            branch: &str,
            _: &CheckoutOptions,
        ) -> Result<CheckoutBranchResponse, ClientError> {
            self.log(&format!("checkout {branch}"))?;
            Ok(CheckoutBranchResponse {
                success: true,
                branch: branch.to_owned(),
                previous_branch: None,
                current_branch: Some(branch.to_owned()),
            })
        }
        fn git_checkout_commit(&self, _: &str, hash: &str) -> Result<GitSuccess, ClientError> {
            self.log(&format!("checkout-commit {hash}"))?;
            Ok(GitSuccess { success: true })
        }
        fn git_cherry_pick(&self, _: &str, h: &str) -> Result<GitOperationResult, ClientError> {
            self.log(&format!("cherry-pick {h}"))?;
            Ok(GitOperationResult {
                success: false,
                conflict: Some(true),
                conflict_files: Some(vec!["a.rs".into(), "b.rs".into()]),
            })
        }
        fn git_revert_commit(&self, _: &str, h: &str) -> Result<GitOperationResult, ClientError> {
            self.log(&format!("revert-commit {h}"))?;
            Ok(GitOperationResult {
                success: true,
                conflict: None,
                conflict_files: None,
            })
        }
        fn git_reset_to_commit(
            &self,
            _: &str,
            h: &str,
            mode: ResetMode,
            force: bool,
        ) -> Result<GitSuccess, ClientError> {
            self.log(&format!("reset {h} {mode:?} {force}"))?;
            Ok(GitSuccess { success: true })
        }
        fn git_log(&self, _: &str, _: &GitLogOptions) -> Result<GitLogResponse, ClientError> {
            unimplemented!()
        }
        fn git_commit_files(
            &self,
            _: &str,
            _: &str,
        ) -> Result<GitCommitFilesResponse, ClientError> {
            unimplemented!()
        }
        fn git_commit_file_diff(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<CommitFileDiffResponse, ClientError> {
            unimplemented!()
        }
        fn git_stashes(&self, _: &str) -> Result<GitStashList, ClientError> {
            unimplemented!()
        }
        fn git_stash_file_counts(
            &self,
            _: &str,
            _: &[&str],
        ) -> Result<GitStashFileCounts, ClientError> {
            unimplemented!()
        }
        fn git_stash_push(
            &self,
            _: &str,
            _: Option<&str>,
        ) -> Result<GitStashPushResult, ClientError> {
            unimplemented!()
        }
        fn git_stash_apply(&self, _: &str, _: &str) -> Result<GitStashRefResult, ClientError> {
            unimplemented!()
        }
        fn git_stash_pop(&self, _: &str, _: &str) -> Result<GitStashRefResult, ClientError> {
            unimplemented!()
        }
        fn git_stash_drop(&self, _: &str, _: &str) -> Result<GitStashRefResult, ClientError> {
            unimplemented!()
        }
        fn git_push(&self, _: &str, _: &PushOptions) -> Result<GitPushResult, ClientError> {
            self.log("push")?;
            Ok(GitPushResult {
                success: true,
                pushed: Vec::new(),
                repo: String::new(),
                git_ref: serde_json::Value::Null,
            })
        }
        fn git_pull(&self, _: &str, options: &PullOptions) -> Result<GitPullResult, ClientError> {
            self.log(&format!(
                "pull {} {} {:?}",
                options.remote.clone().unwrap_or_default(),
                options.branch.clone().unwrap_or_default(),
                options.rebase
            ))?;
            Ok(GitPullResult {
                success: true,
                summary: GitCommitSummary::default(),
                files: (0..self.pull_files).map(|i| format!("f{i}")).collect(),
                insertions: LineCounts::default(),
                deletions: LineCounts::default(),
            })
        }
        fn git_fetch(&self, _: &str, options: &FetchOptions) -> Result<GitSuccess, ClientError> {
            self.log(&format!(
                "fetch {}",
                options.remote.clone().unwrap_or_default()
            ))?;
            Ok(OK)
        }
        fn git_remotes(&self, _: &str) -> Result<Vec<GitRemote>, ClientError> {
            unimplemented!()
        }
        fn git_remote_url(&self, _: &str, _: Option<&str>) -> Result<GitRemoteUrl, ClientError> {
            unimplemented!()
        }
        fn git_remove_remote(&self, _: &str, _: &str) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_merge(&self, _: &str, _: &str) -> Result<GitOperationResult, ClientError> {
            unimplemented!()
        }
        fn git_merge_abort(&self, _: &str) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_merge_continue(&self, _: &str) -> Result<GitOperationResult, ClientError> {
            unimplemented!()
        }
        fn git_rebase(&self, _: &str, _: &str) -> Result<GitOperationResult, ClientError> {
            unimplemented!()
        }
        fn git_rebase_abort(&self, _: &str) -> Result<GitSuccess, ClientError> {
            unimplemented!()
        }
        fn git_rebase_continue(&self, _: &str) -> Result<GitOperationResult, ClientError> {
            unimplemented!()
        }
        fn git_conflict_details(&self, _: &str) -> Result<MergeConflictDetails, ClientError> {
            unimplemented!()
        }
    }

    fn origin() -> GitRemote {
        GitRemote {
            name: "origin".into(),
            fetch_url: "u".into(),
            push_url: "u".into(),
        }
    }

    fn st(ahead: u64, behind: u64, dirty: bool) -> GitStatus {
        GitStatus {
            ahead,
            behind,
            files: if dirty {
                vec![GitStatusFile::new("a.rs", " ", "M")]
            } else {
                Vec::new()
            },
            ..GitStatus::default()
        }
    }

    fn sync(api: &Fake, action: SyncAction) -> Result<SyncOutcome, String> {
        let remote = origin();
        run_sync(
            api,
            "/r",
            action,
            Some(&remote),
            Some("origin/main"),
            &[origin()],
        )
    }

    fn done(text: &str) -> Result<SyncOutcome, String> {
        Ok(SyncOutcome::Done(text.to_owned()))
    }

    #[test]
    fn checkout_skips_the_current_branch_and_strips_remotes() {
        let api = Fake::new(vec![]);
        assert_eq!(checkout_branch(&api, "/r", "main", Some("main")), None);
        assert_eq!(
            checkout_branch(&api, "/r", "remotes/origin/dev", Some("main")),
            Some(Ok("Checked out origin/dev".into()))
        );
        assert_eq!(api.calls(), ["checkout origin/dev"]);
    }

    #[test]
    fn create_branch_checks_out_and_pushes_upstream() {
        let api = Fake::new(vec![]);
        let toasts = create_branch(&api, "/r", "feat/x", Some("main"), None).unwrap();
        assert_eq!(
            api.calls(),
            ["create feat/x main", "checkout feat/x", "push"]
        );
        assert_eq!(
            toasts,
            [
                Toast::success("Created branch feat/x"),
                Toast::success("Set upstream for feat/x to origin")
            ]
        );
    }

    #[test]
    fn create_branch_warns_when_the_push_fails() {
        let mut api = Fake::new(vec![]);
        api.fail_on = Some("push");
        let toasts = create_branch(&api, "/r", "x", None, Some("up")).unwrap();
        assert_eq!(api.calls()[0], "create x HEAD");
        assert_eq!(toasts[1].kind, ToastKind::Warning);
        assert_eq!(
            toasts[1].detail.as_deref(),
            Some("Upstream setup failed: boom")
        );
    }

    #[test]
    fn commit_actions_toast_like_react() {
        let api = Fake::new(vec![]);
        assert_eq!(
            run_commit_action(&api, "/r", "abc", CommitAction::Checkout),
            [Toast::success("Checked out (detached HEAD)")]
        );
        assert!(run_commit_action(&api, "/r", "abc", CommitAction::Revert).is_empty());
        let conflict = run_commit_action(&api, "/r", "abc", CommitAction::CherryPick);
        assert_eq!(conflict[0].kind, ToastKind::Warning);
        assert_eq!(conflict[0].text, "Conflicts during cherry-pick");
        assert_eq!(conflict[0].detail.as_deref(), Some("a.rs\nb.rs"));
        assert!(
            run_commit_action(
                &api,
                "/r",
                "abc",
                CommitAction::Reset(crate::model::ResetMode::Hard)
            )
            .is_empty()
        );
        assert_eq!(
            api.calls(),
            [
                "checkout-commit abc",
                "revert-commit abc",
                "cherry-pick abc",
                "reset abc Hard true"
            ]
        );
    }

    #[test]
    fn branch_names_are_sanitized_like_react() {
        assert_eq!(sanitize_branch_name("  my new  branch! "), "my-new-branch");
        assert_eq!(sanitize_branch_name("/-feat//x-/y-"), "feat/x/y");
        assert_eq!(sanitize_branch_name("a--b"), "a-b");
    }

    #[test]
    fn sync_up_to_date() {
        let api = Fake::new(vec![st(0, 0, false)]);
        assert_eq!(sync(&api, SyncAction::Sync), done("Already up to date"));
        assert_eq!(api.calls(), ["fetch origin", "status", "status"]);
    }

    #[test]
    fn sync_blocked_when_behind_and_dirty() {
        let api = Fake::new(vec![st(0, 2, true)]);
        assert_eq!(
            sync(&api, SyncAction::Sync),
            Ok(SyncOutcome::Blocked(
                "Commit or stash your changes before syncing".into()
            ))
        );
        assert_eq!(api.calls(), ["fetch origin", "status"]);
    }

    #[test]
    fn sync_pulls_then_pushes() {
        let mut api = Fake::new(vec![st(0, 1, false), st(1, 0, false)]);
        api.pull_files = 2;
        assert_eq!(
            sync(&api, SyncAction::Sync),
            done("Pulled 2 files from origin and pushed to upstream")
        );
        assert_eq!(
            api.calls(),
            [
                "fetch origin",
                "status",
                "pull origin main Some(true)",
                "status",
                "push"
            ]
        );
    }

    #[test]
    fn sync_push_only_and_pull_only() {
        let api = Fake::new(vec![st(3, 0, true)]);
        assert_eq!(sync(&api, SyncAction::Sync), done("Pushed to origin"));
        let mut api = Fake::new(vec![st(0, 1, false)]);
        api.pull_files = 1;
        assert_eq!(
            sync(&api, SyncAction::Sync),
            done("Pulled 1 file from origin")
        );
    }

    #[test]
    fn fetch_pull_push_toasts() {
        let api = Fake::new(vec![]);
        assert_eq!(sync(&api, SyncAction::Fetch), done("Fetched from origin"));
        assert_eq!(
            sync(&api, SyncAction::Pull),
            done("Pulled 0 files from origin")
        );
        assert_eq!(sync(&api, SyncAction::Push), done("Pushed to origin"));
        let mut api = Fake::new(vec![]);
        api.pull_files = 1;
        assert_eq!(
            sync(&api, SyncAction::Pull),
            done("Pulled 1 file from origin")
        );
        api.pull_files = 3;
        assert_eq!(
            sync(&api, SyncAction::Pull),
            done("Pulled 3 files from origin")
        );
    }

    #[test]
    fn push_names_tracking_remote_without_pushed_refs() {
        let api = Fake::new(vec![]);
        let upstream = GitRemote {
            name: "upstream".into(),
            ..origin()
        };
        let out = run_sync(
            &api,
            "/r",
            SyncAction::Push,
            None,
            Some("fork/x"),
            &[upstream],
        );
        assert_eq!(out, done("Pushed to fork"));
        let out = run_sync(&api, "/r", SyncAction::Push, None, None, &[]);
        assert_eq!(out, done("Pushed to origin"));
    }

    #[test]
    fn missing_remote_and_failures() {
        let api = Fake::new(vec![]);
        let run = |action| run_sync(&api, "/r", action, None, None, &[]);
        assert_eq!(
            run(SyncAction::Fetch),
            Err("No remote available for fetch".into())
        );
        assert_eq!(
            run(SyncAction::Pull),
            Err("No remote available for pull".into())
        );
        assert_eq!(
            run(SyncAction::Sync),
            Err("No remote available for sync".into())
        );
        assert!(api.calls().is_empty());

        let mut api = Fake::new(vec![]);
        api.fail_on = Some("fetch");
        assert_eq!(sync(&api, SyncAction::Sync), Err("boom".into()));
        assert_eq!(api.calls(), ["fetch origin"]);
    }

    #[test]
    fn error_text_falls_back() {
        let no_message = ClientError::Server {
            status: 500,
            code: None,
            message: None,
            reason: None,
            messages: None,
            retry_after: None,
            locked: false,
        };
        assert_eq!(error_text(&no_message, "Pull failed"), "Pull failed");
        assert_eq!(error_text(&ClientError::Timeout, "x"), "request timed out");
    }

    fn model(message: &str, staged: &[&str]) -> GitStatusModel {
        let mut model = GitStatusModel::new();
        model.set_status(GitStatus {
            files: staged
                .iter()
                .map(|p| GitStatusFile::new(*p, "M", " "))
                .collect(),
            ..GitStatus::default()
        });
        model.set_commit_message(message);
        model
    }

    fn texts(report: &CommitReport) -> Vec<(ToastKind, &str)> {
        report
            .toasts
            .iter()
            .map(|t| (t.kind, t.text.as_str()))
            .collect()
    }

    #[test]
    fn commit_sends_sorted_staged_paths() {
        let api = Fake::new(vec![]);
        let m = model("  msg ", &["b.rs", "a.rs"]);
        let report = run_commit(&api, "/r", &m, false, Some("origin/main"), &[origin()]);
        assert_eq!(texts(&report), [(ToastKind::Success, "Commit created")]);
        assert!(report.committed && !report.celebrate);
        assert_eq!(api.calls(), ["commit msg [a.rs,b.rs]"]);
    }

    #[test]
    fn commit_rejects_without_message_or_staged() {
        let api = Fake::new(vec![]);
        let report = run_commit(&api, "/r", &model(" ", &["a"]), false, None, &[]);
        assert_eq!(
            texts(&report),
            [(ToastKind::Error, "Enter a commit message")]
        );
        let report = run_commit(&api, "/r", &model("m", &[]), false, None, &[]);
        assert_eq!(
            texts(&report),
            [(ToastKind::Error, "Stage at least one file to commit")]
        );
        assert!(api.calls().is_empty());
    }

    #[test]
    fn commit_and_sync_pushes() {
        let api = Fake::new(vec![st(1, 0, false)]);
        let m = model("m", &["a.rs"]);
        let report = run_commit(&api, "/r", &m, true, Some("origin/main"), &[origin()]);
        assert_eq!(
            texts(&report),
            [
                (ToastKind::Success, "Commit created"),
                (ToastKind::Success, "Pushed to origin")
            ]
        );
        assert!(report.celebrate);
        assert_eq!(
            api.calls(),
            [
                "commit m [a.rs]",
                "fetch origin",
                "status",
                "status",
                "push"
            ]
        );
    }

    #[test]
    fn commit_and_sync_blocked_and_failures() {
        let api = Fake::new(vec![st(0, 1, true)]);
        let m = model("m", &["a.rs"]);
        let report = run_commit(&api, "/r", &m, true, None, &[origin()]);
        assert_eq!(
            texts(&report),
            [
                (ToastKind::Success, "Commit created"),
                (
                    ToastKind::Error,
                    "Commit or stash your changes before syncing"
                )
            ]
        );
        assert!(report.committed && !report.celebrate);

        let report = run_commit(&api, "/r", &m, true, None, &[]);
        assert_eq!(report.toasts[1].text, "No remote available");

        let mut api = Fake::new(vec![]);
        api.fail_on = Some("commit");
        let report = run_commit(&api, "/r", &m, false, None, &[]);
        assert_eq!(texts(&report), [(ToastKind::Error, "boom")]);
        assert!(!report.committed);
    }

    #[test]
    fn file_actions() {
        let api = Fake::new(vec![]);
        assert_eq!(
            run_file_action(&api, "/r", "a.rs", FileAction::Stage),
            Ok(())
        );
        assert_eq!(
            run_file_action(&api, "/r", "a.rs", FileAction::Unstage),
            Ok(())
        );
        assert_eq!(
            run_file_action(&api, "/r", "a.rs", FileAction::Discard),
            Ok(())
        );
        assert_eq!(
            api.calls(),
            ["stage a.rs", "unstage a.rs", "revert a.rs Working"]
        );
        assert_eq!(revert_file(&api, "/r", "a.rs"), Ok("Reverted a.rs".into()));

        let mut api = Fake::new(vec![]);
        api.fail_on = Some("revert");
        assert_eq!(
            run_file_action(&api, "/r", "a.rs", FileAction::Discard),
            Err("boom".into())
        );
    }
}
