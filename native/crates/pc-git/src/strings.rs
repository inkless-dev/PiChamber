//! The Git panel's user-facing English text, verbatim from the React
//! components (`CommitSection.tsx`, `ChangesPanel.tsx`, `SyncActions.tsx`,
//! `GitView.tsx` toasts, `GitEmptyState.tsx`). Plurals follow React: a
//! count of 1 is singular, everything else plural.

pub const COMMIT_TITLE: &str = "Commit";
pub const COMMIT_HINT_NO_STAGED: &str = "Stage files to enable commit.";
pub const COMMIT_PLACEHOLDER: &str = "Commit message";
pub const COMMIT_BUTTON: &str = "Commit";
pub const COMMIT_BUTTON_BUSY: &str = "Committing...";
pub const COMMIT_AND_SYNC_BUTTON: &str = "Commit & sync";
pub const COMMIT_AND_SYNC_BUTTON_BUSY: &str = "Syncing...";
pub const COMMIT_AND_SYNC_ARIA: &str = "Commit and sync";
pub const COMMIT_ERROR_NO_MESSAGE: &str = "Enter a commit message";
pub const COMMIT_ERROR_NOTHING_STAGED: &str = "Stage at least one file to commit";
pub const COMMIT_CREATED: &str = "Commit created";
pub const EMPTY_TITLE: &str = "Working tree clean";
pub const EMPTY_DESCRIPTION: &str = "All changes have been committed";
pub const CHECKING_REPOSITORY: &str = "Checking repository...";
pub const NO_DIRECTORY: &str = "Select a session or directory to view Git status";
pub const REVERT_ALL_BUTTON: &str = "Revert all";
pub const REVERT_ALL_TITLE: &str = "Revert all changes?";
pub const REVERT_FOLDER_TITLE: &str = "Revert folder changes?";
pub const REVERT_FOLDER_BUTTON: &str = "Revert folder";
pub const REVERTING: &str = "Reverting...";
pub const REVERT_FILE_TOOLTIP: &str = "Revert changes";
pub const SYNC_ARIA: &str = "Sync changes";
pub const SYNC_BLOCKED: &str = "Commit or stash your changes before syncing";
pub const SYNC_NO_REMOTES: &str = "No remotes configured";
pub const SYNC_UP_TO_DATE: &str = "Already up to date";
pub const STAGE_FAILED: &str = "Failed to stage changes";
pub const UNSTAGE_FAILED: &str = "Failed to unstage changes";
pub const REVERT_FAILED: &str = "Failed to revert changes";
pub const COMMIT_FAILED: &str = "Failed to create commit";
pub const NO_REMOTE_FOR_FETCH: &str = "No remote available for fetch";
pub const NO_REMOTE_FOR_PULL: &str = "No remote available for pull";
pub const NO_REMOTE_FOR_SYNC: &str = "No remote available for sync";
pub const NO_REMOTE_AVAILABLE: &str = "No remote available";
pub const FETCH_FAILED: &str = "fetch failed";
pub const PULL_FAILED: &str = "Pull failed";
pub const PUSH_FAILED: &str = "push failed";
pub const SYNC_FAILED: &str = "Sync changes failed";

/// `1 file` / `N files`.
pub fn file_count_label(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

fn files_word(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

/// `Revert N changed file(s)? This cannot be undone.`
pub fn revert_all_description(count: usize) -> String {
    let noun = if count == 1 {
        "changed file"
    } else {
        "changed files"
    };
    format!("Revert {count} {noun}? This cannot be undone.")
}

/// `This will discard local changes in N file(s) under <path>.`
pub fn revert_folder_description(count: usize, path: &str) -> String {
    format!(
        "This will discard local changes in {count} {} under {path}.",
        files_word(count)
    )
}

/// Toast after reverting: success, total failure (`None`: show the first
/// error), or partial.
pub fn reverted_message(total: usize, failed: usize) -> Option<String> {
    if failed == 0 {
        return Some(format!("Reverted {total} {}", files_word(total)));
    }
    if failed >= total {
        return None;
    }
    let ok = total - failed;
    Some(format!("Reverted {ok} {}, {failed} failed", files_word(ok)))
}

/// `Reverted <path>` (one file, from the row or the stacked diff).
pub fn reverted_file_message(path: &str) -> String {
    format!("Reverted {path}")
}

/// `Pulled N file(s) from <remote>`.
pub fn pulled_message(files: usize, remote: &str) -> String {
    format!("Pulled {files} {} from {remote}", files_word(files))
}

/// `Fetched from <remote>`.
pub fn fetched_message(remote: &str) -> String {
    format!("Fetched from {remote}")
}

/// `Pushed to <remote>`.
pub fn pushed_message(remote: &str) -> String {
    format!("Pushed to {remote}")
}

/// Toast after the sync button (fetch, pull if behind, push if ahead).
pub fn sync_outcome_message(pulled_files: usize, pushed: bool, remote: &str) -> String {
    match (pulled_files > 0, pushed) {
        (true, true) => format!(
            "Pulled {pulled_files} {} from {remote} and pushed to upstream",
            files_word(pulled_files)
        ),
        (true, false) => pulled_message(pulled_files, remote),
        (false, true) => pushed_message(remote),
        (false, false) => SYNC_UP_TO_DATE.to_owned(),
    }
}

pub const BANNER_ABORT: &str = "Abort";
pub const BANNER_CONTINUE: &str = "Continue";
pub const BANNER_RESOLVE: &str = "Resolve with AI";
