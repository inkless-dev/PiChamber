//! `impl GitHistoryApi for HttpClient`: the `gitHistoryHttp.ts` routes.

use pc_client::{ClientError, HttpClient, Method};
use serde::Serialize;

use crate::api::*;
use crate::model::*;

#[derive(Serialize)]
struct HashBody<'a> {
    hash: &'a str,
}

#[derive(Serialize)]
struct RefBody<'a> {
    #[serde(rename = "ref")]
    stash_ref: &'a str,
}

impl GitHistoryApi for HttpClient {
    fn git_commit(
        &self,
        directory: &str,
        input: &CommitInput,
    ) -> Result<GitCommitResult, ClientError> {
        if input.message.trim().is_empty() {
            return Err(invalid("message is required"));
        }
        send(
            self,
            Method::Post,
            "/api/git/commit",
            directory,
            Some(input),
            HOOK_TIMEOUT,
        )
    }

    fn git_branches(&self, directory: &str) -> Result<GitBranches, ClientError> {
        get(self, "/api/git/branches", directory, &[], BRANCHES_TIMEOUT)
    }

    fn git_create_branch(
        &self,
        directory: &str,
        name: &str,
        start_point: Option<&str>,
    ) -> Result<GitBranchResult, ClientError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            start_point: Option<&'a str>,
        }
        let name = required(name, "name is required")?;
        send(
            self,
            Method::Post,
            "/api/git/branches",
            directory,
            Some(&Body { name, start_point }),
            HOOK_TIMEOUT,
        )
    }

    fn git_rename_branch(
        &self,
        directory: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<GitBranchResult, ClientError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            old_name: &'a str,
            new_name: &'a str,
        }
        let old_name = required(old_name, "oldName is required")?;
        let new_name = required(new_name, "newName is required")?;
        send(
            self,
            Method::Put,
            "/api/git/branches/rename",
            directory,
            Some(&Body { old_name, new_name }),
            INDEX_TIMEOUT,
        )
    }

    fn git_delete_branch(
        &self,
        directory: &str,
        branch: &str,
        force: bool,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            force: bool,
        }
        let branch = required(branch, "branch is required to delete a branch")?;
        send(
            self,
            Method::Delete,
            "/api/git/branches",
            directory,
            Some(&Body { branch, force }),
            INDEX_TIMEOUT,
        )
    }

    fn git_delete_remote_branch(
        &self,
        directory: &str,
        branch: &str,
        remote: Option<&str>,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            remote: Option<&'a str>,
        }
        let branch = required(branch, "branch is required to delete remote branch")?;
        send(
            self,
            Method::Delete,
            "/api/git/remote-branches",
            directory,
            Some(&Body { branch, remote }),
            NETWORK_TIMEOUT,
        )
    }

    fn git_checkout(
        &self,
        directory: &str,
        branch: &str,
        options: &CheckoutOptions,
    ) -> Result<CheckoutBranchResponse, ClientError> {
        if branch.trim().is_empty() {
            return Err(invalid("branch is required"));
        }
        let mut body = serde_json::Map::new();
        body.insert("branch".into(), branch.into());
        if let Some(expected) = &options.expected_current {
            body.insert("expectedCurrent".into(), expected.clone().into());
        }
        if options.local_only {
            body.insert("localOnly".into(), true.into());
        }
        send(
            self,
            Method::Post,
            "/api/git/checkout",
            directory,
            Some(&body),
            HOOK_TIMEOUT,
        )
    }

    fn git_checkout_commit(&self, directory: &str, hash: &str) -> Result<GitSuccess, ClientError> {
        let hash = commit_hash(hash)?;
        send(
            self,
            Method::Post,
            "/api/git/checkout-commit",
            directory,
            Some(&HashBody { hash }),
            HOOK_TIMEOUT,
        )
    }

    fn git_cherry_pick(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitOperationResult, ClientError> {
        let hash = commit_hash(hash)?;
        send(
            self,
            Method::Post,
            "/api/git/cherry-pick",
            directory,
            Some(&HashBody { hash }),
            HOOK_TIMEOUT,
        )
    }

    fn git_revert_commit(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitOperationResult, ClientError> {
        let hash = commit_hash(hash)?;
        send(
            self,
            Method::Post,
            "/api/git/revert-commit",
            directory,
            Some(&HashBody { hash }),
            HOOK_TIMEOUT,
        )
    }

    fn git_reset_to_commit(
        &self,
        directory: &str,
        hash: &str,
        mode: ResetMode,
        force: bool,
    ) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            hash: &'a str,
            mode: ResetMode,
            force: bool,
        }
        let hash = commit_hash(hash)?;
        send(
            self,
            Method::Post,
            "/api/git/reset-to-commit",
            directory,
            Some(&Body { hash, mode, force }),
            HOOK_TIMEOUT,
        )
    }

    fn git_log(
        &self,
        directory: &str,
        options: &GitLogOptions,
    ) -> Result<GitLogResponse, ClientError> {
        let max_count = options.max_count.map(|n| n.to_string());
        let mut extra = Vec::new();
        if let Some(max_count) = max_count.as_deref() {
            extra.push(("maxCount", max_count));
        }
        for (key, value) in [
            ("from", &options.from),
            ("to", &options.to),
            ("file", &options.file),
        ] {
            if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
                extra.push((key, value));
            }
        }
        if options.all {
            extra.push(("all", "true"));
        }
        get(self, "/api/git/log", directory, &extra, READ_TIMEOUT)
    }

    fn git_commit_files(
        &self,
        directory: &str,
        hash: &str,
    ) -> Result<GitCommitFilesResponse, ClientError> {
        let hash = required(hash, "hash parameter is required")?;
        get(
            self,
            "/api/git/commit-files",
            directory,
            &[("hash", hash)],
            READ_TIMEOUT,
        )
    }

    fn git_commit_file_diff(
        &self,
        directory: &str,
        hash: &str,
        path: &str,
        binary: bool,
    ) -> Result<CommitFileDiffResponse, ClientError> {
        let hash = commit_hash(hash)?;
        let path = required(path, "path parameter is required")?;
        let mut extra = vec![("hash", hash), ("path", path)];
        if binary {
            extra.push(("binary", "true"));
        }
        get(
            self,
            "/api/git/commit-file-diff",
            directory,
            &extra,
            READ_TIMEOUT,
        )
    }

    fn git_stashes(&self, directory: &str) -> Result<GitStashList, ClientError> {
        get(self, "/api/git/stashes", directory, &[], READ_TIMEOUT)
    }

    fn git_stash_file_counts(
        &self,
        directory: &str,
        refs: &[&str],
    ) -> Result<GitStashFileCounts, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            refs: &'a [&'a str],
        }
        let query = [("directory", dir(directory)?)];
        self.json(
            Method::Post,
            "/api/git/stashes/file-counts",
            &query,
            Some(&Body { refs }),
            read(READ_TIMEOUT),
        )
    }

    fn git_stash_push(
        &self,
        directory: &str,
        message: Option<&str>,
    ) -> Result<GitStashPushResult, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            message: Option<&'a str>,
        }
        send(
            self,
            Method::Post,
            "/api/git/stash",
            directory,
            Some(&Body { message }),
            INDEX_TIMEOUT,
        )
    }

    fn git_stash_apply(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/stash/apply",
            directory,
            Some(&RefBody { stash_ref }),
            INDEX_TIMEOUT,
        )
    }

    fn git_stash_pop(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/stash/pop",
            directory,
            Some(&RefBody { stash_ref }),
            INDEX_TIMEOUT,
        )
    }

    fn git_stash_drop(
        &self,
        directory: &str,
        stash_ref: &str,
    ) -> Result<GitStashRefResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/stash/drop",
            directory,
            Some(&RefBody { stash_ref }),
            INDEX_TIMEOUT,
        )
    }

    fn git_push(
        &self,
        directory: &str,
        options: &PushOptions,
    ) -> Result<GitPushResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/push",
            directory,
            Some(options),
            NETWORK_TIMEOUT,
        )
    }

    fn git_pull(
        &self,
        directory: &str,
        options: &PullOptions,
    ) -> Result<GitPullResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/pull",
            directory,
            Some(options),
            NETWORK_TIMEOUT,
        )
    }

    fn git_fetch(
        &self,
        directory: &str,
        options: &FetchOptions,
    ) -> Result<GitSuccess, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/fetch",
            directory,
            Some(options),
            NETWORK_TIMEOUT,
        )
    }

    fn git_remotes(&self, directory: &str) -> Result<Vec<GitRemote>, ClientError> {
        get(self, "/api/git/remotes", directory, &[], READ_TIMEOUT)
    }

    fn git_remote_url(
        &self,
        directory: &str,
        remote: Option<&str>,
    ) -> Result<GitRemoteUrl, ClientError> {
        let extra: Vec<(&str, &str)> = remote
            .filter(|r| !r.is_empty())
            .map(|r| vec![("remote", r)])
            .unwrap_or_default();
        get(self, "/api/git/remote-url", directory, &extra, READ_TIMEOUT)
    }

    fn git_remove_remote(&self, directory: &str, remote: &str) -> Result<GitSuccess, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            remote: &'a str,
        }
        let remote = remote.trim();
        let remote = required(remote, "remote is required to remove a remote")?;
        send(
            self,
            Method::Delete,
            "/api/git/remotes",
            directory,
            Some(&Body { remote }),
            INDEX_TIMEOUT,
        )
    }

    fn git_merge(&self, directory: &str, branch: &str) -> Result<GitOperationResult, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            branch: &'a str,
        }
        let branch = required(branch, "branch parameter is required for merge")?;
        send(
            self,
            Method::Post,
            "/api/git/merge",
            directory,
            Some(&Body { branch }),
            HOOK_TIMEOUT,
        )
    }

    fn git_merge_abort(&self, directory: &str) -> Result<GitSuccess, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/merge/abort",
            directory,
            NO_BODY,
            HOOK_TIMEOUT,
        )
    }

    fn git_merge_continue(&self, directory: &str) -> Result<GitOperationResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/merge/continue",
            directory,
            NO_BODY,
            HOOK_TIMEOUT,
        )
    }

    fn git_rebase(&self, directory: &str, onto: &str) -> Result<GitOperationResult, ClientError> {
        #[derive(Serialize)]
        struct Body<'a> {
            onto: &'a str,
        }
        let onto = required(onto, "onto parameter is required for rebase")?;
        send(
            self,
            Method::Post,
            "/api/git/rebase",
            directory,
            Some(&Body { onto }),
            HOOK_TIMEOUT,
        )
    }

    fn git_rebase_abort(&self, directory: &str) -> Result<GitSuccess, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/rebase/abort",
            directory,
            NO_BODY,
            HOOK_TIMEOUT,
        )
    }

    fn git_rebase_continue(&self, directory: &str) -> Result<GitOperationResult, ClientError> {
        send(
            self,
            Method::Post,
            "/api/git/rebase/continue",
            directory,
            NO_BODY,
            HOOK_TIMEOUT,
        )
    }

    fn git_conflict_details(&self, directory: &str) -> Result<MergeConflictDetails, ClientError> {
        get(
            self,
            "/api/git/conflict-details",
            directory,
            &[],
            READ_TIMEOUT,
        )
    }
}
