//! `impl GitApi for HttpClient`: the `gitStatusHttp.ts` routes.

use pc_client::{ClientError, HttpClient, Method};
use serde::Serialize;

use crate::api::*;
use crate::model::*;

#[derive(Serialize)]
struct PathsBody {
    paths: Vec<String>,
}

impl GitApi for HttpClient {
    fn git_check(&self, directory: &str) -> Result<bool, ClientError> {
        let response: GitCheckResponse = get(self, "/api/git/check", directory, &[], READ_TIMEOUT)?;
        Ok(response.is_git_repository)
    }

    fn git_init(&self, directory: &str) -> Result<GitInitResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/init",
            directory,
            NO_BODY,
            INDEX_TIMEOUT,
        )
    }

    fn git_status(&self, directory: &str, light: bool) -> Result<GitStatus, ClientError> {
        let extra: &[(&str, &str)] = if light { &[("mode", "light")] } else { &[] };
        get(self, "/api/git/status", directory, extra, READ_TIMEOUT)
    }

    fn git_primary_root(&self, directory: &str) -> Result<GitRoot, ClientError> {
        get(self, "/api/git/primary-root", directory, &[], READ_TIMEOUT)
    }

    fn git_toplevel(&self, directory: &str) -> Result<GitRoot, ClientError> {
        get(self, "/api/git/toplevel", directory, &[], READ_TIMEOUT)
    }

    fn git_diff(&self, directory: &str, query: &DiffQuery) -> Result<GitDiffResponse, ClientError> {
        let path = required(&query.path, "path is required to fetch git diff")?;
        let context = query.context_lines.map(|c| c.to_string());
        let mut extra = vec![("path", path), ("source", query.source.as_str())];
        // `getGitDiff` keeps the legacy flag for older servers.
        if query.source == GitDiffSource::Staged {
            extra.push(("staged", "true"));
        }
        if let Some(context) = context.as_deref() {
            extra.push(("context", context));
        }
        get(self, "/api/git/diff", directory, &extra, READ_TIMEOUT)
    }

    fn git_range_diff(
        &self,
        directory: &str,
        query: &RangeDiffQuery,
    ) -> Result<GitDiffResponse, ClientError> {
        if query.base.is_empty() || query.head.is_empty() {
            return Err(invalid(
                "base and head are required to fetch git range diff",
            ));
        }
        let context = query.context_lines.map(|c| c.to_string());
        let mut extra = vec![("base", query.base.as_str()), ("head", query.head.as_str())];
        if let Some(path) = query.path.as_deref().filter(|p| !p.is_empty()) {
            extra.push(("path", path));
        }
        if let Some(context) = context.as_deref() {
            extra.push(("context", context));
        }
        get(self, "/api/git/range-diff", directory, &extra, READ_TIMEOUT)
    }

    fn git_file_diff(
        &self,
        directory: &str,
        path: &str,
        staged: bool,
    ) -> Result<GitFileDiffResponse, ClientError> {
        let path = required(path, "path is required to fetch git file diff")?;
        let mut extra = vec![("path", path)];
        if staged {
            extra.push(("staged", "true"));
        }
        get(self, "/api/git/file-diff", directory, &extra, READ_TIMEOUT)
    }

    fn git_stage(&self, directory: &str, paths: &[&str]) -> Result<GitSuccess, ClientError> {
        let paths = path_list(paths, "path is required to stage git changes")?;
        send(
            self,
            Method::Post,
            "/api/git/stage",
            directory,
            Some(&PathsBody { paths }),
            INDEX_TIMEOUT,
        )
    }

    fn git_unstage(&self, directory: &str, paths: &[&str]) -> Result<GitSuccess, ClientError> {
        let paths = path_list(paths, "path is required to unstage git changes")?;
        send(
            self,
            Method::Post,
            "/api/git/unstage",
            directory,
            Some(&PathsBody { paths }),
            INDEX_TIMEOUT,
        )
    }

    fn git_revert_file(
        &self,
        directory: &str,
        path: &str,
        scope: RevertScope,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            path: &'a str,
            scope: RevertScope,
        }
        let path = required(path, "path is required to revert git changes")?;
        send(
            self,
            Method::Post,
            "/api/git/revert",
            directory,
            Some(&Body { path, scope }),
            INDEX_TIMEOUT,
        )
    }

    fn git_apply_hunk(
        &self,
        directory: &str,
        path: &str,
        patch: &str,
        action: HunkAction,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            path: &'a str,
            patch: &'a str,
            action: HunkAction,
        }
        let path = required(path, "path is required to apply a git hunk")?;
        if patch.trim().is_empty() {
            return Err(invalid("patch is required to apply a git hunk"));
        }
        send(
            self,
            Method::Post,
            "/api/git/apply-hunk",
            directory,
            Some(&Body {
                path,
                patch,
                action,
            }),
            INDEX_TIMEOUT,
        )
    }

    fn git_commit_summaries(
        &self,
        directory: &str,
        shas: &[&str],
    ) -> Result<GitCommitSummaries, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            shas: &'a [&'a str],
        }
        // A read over POST: safe to retry.
        let query = [("directory", dir(directory)?)];
        self.json(
            Method::Post,
            "/api/git/commit-summaries",
            &query,
            Some(&Body { shas }),
            read(READ_TIMEOUT),
        )
    }

    fn git_worktrees(&self, directory: &str) -> Result<Vec<GitWorktree>, ClientError> {
        let list: GitWorktreeList = get(self, "/api/git/worktrees", directory, &[], READ_TIMEOUT)?;
        Ok(list.worktrees)
    }

    fn git_worktree_validate(
        &self,
        directory: &str,
        input: &GitWorktreeCreateInput,
    ) -> Result<GitWorktreeValidationResult, ClientError> {
        // Validation has no side effects: keep the retry.
        let query = [("directory", dir(directory)?)];
        self.json(
            Method::Post,
            "/api/git/worktrees/validate",
            &query,
            Some(input),
            read(READ_TIMEOUT),
        )
    }

    fn git_worktree_create(
        &self,
        directory: &str,
        input: &GitWorktreeCreateInput,
    ) -> Result<GitWorktreeCreateResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/worktrees",
            directory,
            Some(input),
            HOOK_TIMEOUT,
        )
    }

    fn git_worktree_remove(
        &self,
        directory: &str,
        worktree: &str,
        force: bool,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            directory: &'a str,
            force: bool,
        }
        let worktree = worktree.trim();
        let worktree = required(worktree, "worktree directory is required")?;
        send(
            self,
            Method::Delete,
            "/api/git/worktrees",
            directory,
            Some(&Body {
                directory: worktree,
                force,
            }),
            HOOK_TIMEOUT,
        )
    }

    fn git_worktree_bootstrap_status(
        &self,
        directory: &str,
    ) -> Result<GitWorktreeBootstrapStatus, ClientError> {
        get(
            self,
            "/api/git/worktrees/bootstrap-status",
            directory,
            &[],
            READ_TIMEOUT,
        )
    }
}
