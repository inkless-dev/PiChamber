//! [`GitApi`]: typed, blocking `/api/git/*` calls on [`HttpClient`],
//! mirroring `packages/ui/src/lib/git/gitStatusHttp.ts` and
//! `gitHistoryHttp.ts` (paths, query parameters, bodies, client-side
//! argument checks).
//!
//! Every route takes `?directory=` (the repository or any folder in it).
//! Failures are [`ClientError`]s; git routes answer `{ error: "text" }`, so
//! the git message is in `ClientError::Server { message, .. }`.
//!
//! Retry and deadlines:
//! - Reads keep `HttpClient`'s one transient retry and use 30 s, except
//!   branches (60 s: it runs `ls-remote` per remote).
//! - Mutations never retry: a lost reply does not mean nothing happened
//!   (a retried commit could commit twice). After a mutation fails with
//!   `Timeout` or `Network`, refresh status instead of assuming either
//!   outcome.
//! - Push, pull, fetch and remote-branch delete wait up to
//!   [`NETWORK_TIMEOUT`]; commit, checkout, merge, rebase and the like run
//!   hooks and wait up to [`HOOK_TIMEOUT`]. The server keeps running git
//!   after a client deadline; there is no cancel route and no progress
//!   stream.
//!
//! Every method blocks; run it on `pc_client::Workers`.

use std::time::Duration;

use pc_client::http::{CallOptions, DEFAULT_TIMEOUT};
use pc_client::{ClientError, HttpClient, Method};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::model::*;

/// Reads (status, diffs, log, stashes, worktrees, remotes).
pub const READ_TIMEOUT: Duration = DEFAULT_TIMEOUT;
/// `GET /branches` asks every remote with `ls-remote`.
pub const BRANCHES_TIMEOUT: Duration = Duration::from_secs(60);
/// Index and ref edits without hooks: stage, unstage, hunks, revert,
/// stash, branch create/rename/delete, remotes.
pub const INDEX_TIMEOUT: Duration = Duration::from_secs(60);
/// Operations that run git hooks: commit, checkout, merge, rebase,
/// cherry-pick, revert-commit, reset, continue/abort, worktree create.
pub const HOOK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Remote round trips: push, pull, fetch, remote-branch delete.
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Query of `GET /api/git/diff`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffQuery {
    pub path: String,
    pub source: GitDiffSource,
    /// Context lines (server default 3).
    pub context_lines: Option<u32>,
}

/// Query of `GET /api/git/range-diff` (three-dot `base...head`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RangeDiffQuery {
    pub base: String,
    pub head: String,
    /// One file, or the whole range when `None`.
    pub path: Option<String>,
    pub context_lines: Option<u32>,
}

/// Repository, status, diff, index and worktree routes (the
/// `gitStatusHttp.ts` half). Implemented for [`HttpClient`] in
/// `api_status.rs`.
///
/// `directory` is the repository (or a folder inside it) on the server.
pub trait GitApi {
    /// `GET /check`.
    fn git_check(&self, directory: &str) -> Result<bool, ClientError>;

    /// `POST /init` (`created: false` when the folder already has `.git`).
    fn git_init(&self, directory: &str) -> Result<GitInitResult, ClientError>;

    /// `GET /status[?mode=light]`. Light skips diff stats, unpublished
    /// counts and the upstream comparison.
    fn git_status(&self, directory: &str, light: bool) -> Result<GitStatus, ClientError>;

    /// `GET /primary-root`: the main worktree's root.
    fn git_primary_root(&self, directory: &str) -> Result<GitRoot, ClientError>;

    /// `GET /toplevel`.
    fn git_toplevel(&self, directory: &str) -> Result<GitRoot, ClientError>;

    /// `GET /diff?path=&source=[&staged=true][&context=]`.
    fn git_diff(&self, directory: &str, query: &DiffQuery) -> Result<GitDiffResponse, ClientError>;

    /// `GET /range-diff?base=&head=[&path=][&context=]`.
    fn git_range_diff(
        &self,
        directory: &str,
        query: &RangeDiffQuery,
    ) -> Result<GitDiffResponse, ClientError>;

    /// `GET /file-diff?path=[&staged=true]`: both file versions.
    fn git_file_diff(
        &self,
        directory: &str,
        path: &str,
        staged: bool,
    ) -> Result<GitFileDiffResponse, ClientError>;

    /// `POST /stage { paths }`.
    fn git_stage(&self, directory: &str, paths: &[&str]) -> Result<GitSuccess, ClientError>;

    /// `POST /unstage { paths }`.
    fn git_unstage(&self, directory: &str, paths: &[&str]) -> Result<GitSuccess, ClientError>;

    /// `POST /revert { path, scope }`: discard a file's changes.
    fn git_revert_file(
        &self,
        directory: &str,
        path: &str,
        scope: RevertScope,
    ) -> Result<GitSuccess, ClientError>;

    /// `POST /apply-hunk { path, patch, action }`: one-hunk patch. A stale
    /// hunk fails its `--check` with nothing applied.
    fn git_apply_hunk(
        &self,
        directory: &str,
        path: &str,
        patch: &str,
        action: HunkAction,
    ) -> Result<GitSuccess, ClientError>;

    /// `POST /commit-summaries { shas }`.
    fn git_commit_summaries(
        &self,
        directory: &str,
        shas: &[&str],
    ) -> Result<GitCommitSummaries, ClientError>;

    /// `GET /worktrees`. Authoritative: an error is never "no worktrees".
    fn git_worktrees(&self, directory: &str) -> Result<Vec<GitWorktree>, ClientError>;

    /// `POST /worktrees/validate`.
    fn git_worktree_validate(
        &self,
        directory: &str,
        input: &GitWorktreeCreateInput,
    ) -> Result<GitWorktreeValidationResult, ClientError>;

    /// `POST /worktrees` (201).
    fn git_worktree_create(
        &self,
        directory: &str,
        input: &GitWorktreeCreateInput,
    ) -> Result<GitWorktreeCreateResult, ClientError>;

    /// `DELETE /worktrees { directory, force }`: a registered, non-primary
    /// worktree; never deletes its branch.
    fn git_worktree_remove(
        &self,
        directory: &str,
        worktree: &str,
        force: bool,
    ) -> Result<GitSuccess, ClientError>;

    /// `GET /worktrees/bootstrap-status`.
    fn git_worktree_bootstrap_status(
        &self,
        directory: &str,
    ) -> Result<GitWorktreeBootstrapStatus, ClientError>;
}

/// Commit, branch, remote, stash, history and merge/rebase routes (the
/// `gitHistoryHttp.ts` half). Implemented for [`HttpClient`] in
/// `api_history.rs`.
pub trait GitHistoryApi {
    /// `POST /commit`.
    fn git_commit(
        &self,
        directory: &str,
        input: &CommitInput,
    ) -> Result<GitCommitResult, ClientError>;

    /// `GET /branches`.
    fn git_branches(&self, directory: &str) -> Result<GitBranches, ClientError>;

    /// `POST /branches { name, startPoint }`: create and check out.
    fn git_create_branch(
        &self,
        directory: &str,
        name: &str,
        start_point: Option<&str>,
    ) -> Result<GitBranchResult, ClientError>;

    /// `PUT /branches/rename { oldName, newName }` (keeps upstream).
    fn git_rename_branch(
        &self,
        directory: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<GitBranchResult, ClientError>;

    /// `DELETE /branches { branch, force }`.
    fn git_delete_branch(
        &self,
        directory: &str,
        branch: &str,
        force: bool,
    ) -> Result<GitSuccess, ClientError>;

    /// `DELETE /remote-branches { branch, remote }`.
    fn git_delete_remote_branch(
        &self,
        directory: &str,
        branch: &str,
        remote: Option<&str>,
    ) -> Result<GitSuccess, ClientError>;

    /// `POST /checkout { branch, expectedCurrent?, localOnly? }`. Never
    /// stashes or forces. A 409 means a guard or git refused; the branch
    /// may still have changed (hooks), so refresh status either way.
    fn git_checkout(
        &self,
        directory: &str,
        branch: &str,
        options: &CheckoutOptions,
    ) -> Result<CheckoutBranchResponse, ClientError>;

    /// `POST /checkout-commit { hash }` (detached HEAD).
    fn git_checkout_commit(&self, directory: &str, hash: &str) -> Result<GitSuccess, ClientError>;

    /// `POST /cherry-pick { hash }`.
    fn git_cherry_pick(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitOperationResult, ClientError>;

    /// `POST /revert-commit { hash }` (`--no-commit`).
    fn git_revert_commit(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitOperationResult, ClientError>;

    /// `POST /reset-to-commit { hash, mode, force }`. Hard refuses a dirty
    /// tree unless `force`.
    fn git_reset_to_commit(
        &self,
        directory: &str,
        hash: &str,
        mode: ResetMode,
        force: bool,
    ) -> Result<GitSuccess, ClientError>;

    /// `GET /log`.
    fn git_log(
        &self,
        directory: &str,
        options: &GitLogOptions,
    ) -> Result<GitLogResponse, ClientError>;

    /// `GET /commit-files?hash=`.
    fn git_commit_files(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitCommitFilesResponse, ClientError>;

    /// `GET /commit-file-diff?hash=&path=[&binary=true]`.
    fn git_commit_file_diff(
        &self,
        directory: &str,
        hash: &str,
        path: &str,
        binary: bool,
    ) -> Result<CommitFileDiffResponse, ClientError>;

    /// `GET /stashes`.
    fn git_stashes(&self, directory: &str) -> Result<GitStashList, ClientError>;

    /// `POST /stashes/file-counts { refs }`.
    fn git_stash_file_counts(
        &self,
        directory: &str,
        refs: &[&str],
    ) -> Result<GitStashFileCounts, ClientError>;

    /// `POST /stash { message }` (untracked files included).
    fn git_stash_push(
        &self,
        directory: &str,
        message: Option<&str>,
    ) -> Result<GitStashPushResult, ClientError>;

    /// `POST /stash/apply { ref }` (restores the index when it can).
    fn git_stash_apply(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError>;

    /// `POST /stash/pop { ref }`: apply, then drop only if that worked.
    fn git_stash_pop(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError>;

    /// `POST /stash/drop { ref }`.
    fn git_stash_drop(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError>;

    /// `POST /push`.
    fn git_push(
        &self,
        directory: &str,
        options: &PushOptions,
    ) -> Result<GitPushResult, ClientError>;

    /// `POST /pull`.
    fn git_pull(
        &self,
        directory: &str,
        options: &PullOptions,
    ) -> Result<GitPullResult, ClientError>;

    /// `POST /fetch`.
    fn git_fetch(&self, directory: &str, options: &FetchOptions)
    -> Result<GitSuccess, ClientError>;

    /// `GET /remotes`.
    fn git_remotes(&self, directory: &str) -> Result<Vec<GitRemote>, ClientError>;

    /// `GET /remote-url[?remote=]` (`origin` by default).
    fn git_remote_url(
        &self,
        directory: &str,
        remote: Option<&str>,
    ) -> Result<GitRemoteUrl, ClientError>;

    /// `DELETE /remotes { remote }` (`origin` is refused).
    fn git_remove_remote(&self, directory: &str, remote: &str) -> Result<GitSuccess, ClientError>;

    /// `POST /merge { branch }`.
    fn git_merge(&self, directory: &str, branch: &str) -> Result<GitOperationResult, ClientError>;

    /// `POST /merge/abort`.
    fn git_merge_abort(&self, directory: &str) -> Result<GitSuccess, ClientError>;

    /// `POST /merge/continue` (commits with the default message).
    fn git_merge_continue(&self, directory: &str) -> Result<GitOperationResult, ClientError>;

    /// `POST /rebase { onto }`.
    fn git_rebase(&self, directory: &str, onto: &str) -> Result<GitOperationResult, ClientError>;

    /// `POST /rebase/abort`.
    fn git_rebase_abort(&self, directory: &str) -> Result<GitSuccess, ClientError>;

    /// `POST /rebase/continue`.
    fn git_rebase_continue(&self, directory: &str) -> Result<GitOperationResult, ClientError>;

    /// `GET /conflict-details`.
    fn git_conflict_details(&self, directory: &str) -> Result<MergeConflictDetails, ClientError>;
}

// Shared by the two impls.

pub(crate) const NO_BODY: Option<&()> = None;

pub(crate) fn read(timeout: Duration) -> CallOptions {
    CallOptions::timeout(timeout)
}

pub(crate) fn write(timeout: Duration) -> CallOptions {
    CallOptions::timeout(timeout).no_retry()
}

pub(crate) fn invalid(message: &str) -> ClientError {
    ClientError::Invalid(message.to_owned())
}

/// Trimmed, non-empty `directory`.
pub(crate) fn dir(directory: &str) -> Result<&str, ClientError> {
    let trimmed = directory.trim();
    if trimmed.is_empty() {
        return Err(invalid("directory is required"));
    }
    Ok(trimmed)
}

pub(crate) fn required<'a>(value: &'a str, message: &str) -> Result<&'a str, ClientError> {
    if value.is_empty() {
        return Err(invalid(message));
    }
    Ok(value)
}

/// Full or abbreviated commit SHA, as the server checks it.
pub(crate) fn commit_hash(hash: &str) -> Result<&str, ClientError> {
    let ok = (7..=40).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit());
    if !ok {
        return Err(invalid("Invalid commit hash"));
    }
    Ok(hash)
}

/// Trims, drops blanks; error when nothing is left (like `stageGitFiles`).
pub(crate) fn path_list(paths: &[&str], message: &str) -> Result<Vec<String>, ClientError> {
    let list: Vec<String> = paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    if list.is_empty() {
        return Err(invalid(message));
    }
    Ok(list)
}

pub(crate) fn get<T: DeserializeOwned>(
    client: &HttpClient,
    route: &str,
    directory: &str,
    extra: &[(&str, &str)],
    timeout: Duration,
) -> Result<T, ClientError> {
    let mut query = vec![("directory", dir(directory)?)];
    query.extend_from_slice(extra);
    client.json(Method::Get, route, &query, NO_BODY, read(timeout))
}

pub(crate) fn send<B: Serialize + ?Sized, T: DeserializeOwned>(
    client: &HttpClient,
    method: Method,
    route: &str,
    directory: &str,
    body: Option<&B>,
    timeout: Duration,
) -> Result<T, ClientError> {
    let query = [("directory", dir(directory)?)];
    client.json(method, route, &query, body, write(timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_checks_fail_before_sending() {
        // Port 1 is never listened on; every case must fail before connecting.
        let client = HttpClient::new("http://127.0.0.1:1", None);
        let is_invalid =
            |r: Result<GitSuccess, ClientError>| matches!(r, Err(ClientError::Invalid(_)));
        assert!(is_invalid(client.git_stage("/repo", &[" ", ""])));
        assert!(is_invalid(client.git_unstage("/repo", &[])));
        assert!(is_invalid(client.git_stage("  ", &["a"])));
        assert!(is_invalid(client.git_apply_hunk(
            "/repo",
            "a",
            "  \n",
            HunkAction::Stage
        )));
        assert!(is_invalid(client.git_checkout_commit("/repo", "xyz")));
        assert!(is_invalid(client.git_reset_to_commit(
            "/repo",
            "abc",
            ResetMode::Hard,
            false
        )));
        assert!(is_invalid(client.git_remove_remote("/repo", "  ")));
        assert!(matches!(
            client.git_commit("/repo", &CommitInput::from_index("  ", vec!["a".into()])),
            Err(ClientError::Invalid(_))
        ));
        assert!(matches!(
            client.git_diff("/repo", &DiffQuery::default()),
            Err(ClientError::Invalid(_))
        ));
    }

    #[test]
    fn commit_hash_bounds() {
        assert!(commit_hash("abcdef0").is_ok());
        assert!(commit_hash(&"a".repeat(40)).is_ok());
        assert!(commit_hash("abcdef").is_err());
        assert!(commit_hash(&"a".repeat(41)).is_err());
    }
}
