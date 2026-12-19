use super::*;
use crate::model::{GitMergeInProgress, GitRebaseInProgress, GitRemoteComparison};

fn file(path: &str, index: &str, working: &str) -> GitStatusFile {
    GitStatusFile::new(path, index, working)
}

fn status(files: Vec<GitStatusFile>) -> GitStatus {
    GitStatus {
        current: Some(Some("main".into())),
        tracking: Some(Some("origin/main".into())),
        is_clean: Some(files.is_empty()),
        files,
        merge_in_progress: Some(None),
        rebase_in_progress: Some(None),
        ..GitStatus::default()
    }
}

fn origin() -> GitRemote {
    GitRemote {
        name: "origin".into(),
        fetch_url: "u".into(),
        push_url: "u".into(),
    }
}

fn mixed() -> GitStatusModel {
    let mut model = GitStatusModel::new();
    model.set_status(status(vec![
        file("src/b.ts", " ", "M"),
        file("A.md", "M", " "),
        file("both.ts", "M", "M"),
        file("new.ts", "?", "?"),
        file("conflict.ts", "U", "U"),
    ]));
    model
}

fn paths(entries: &[&GitStatusFile]) -> Vec<String> {
    entries.iter().map(|f| f.path.clone()).collect()
}

#[test]
fn groups_match_the_react_panel() {
    let model = mixed();
    let groups = model.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].id.title(), "Staged");
    assert_eq!(
        paths(&groups[0].entries),
        vec!["A.md", "both.ts", "conflict.ts"]
    );
    assert_eq!(groups[1].id.title(), "Changes");
    assert_eq!(
        paths(&groups[1].entries),
        vec!["both.ts", "conflict.ts", "new.ts", "src/b.ts"]
    );
    assert_eq!(paths(&model.untracked_entries()), vec!["new.ts"]);
    assert_eq!(paths(&model.conflicted_entries()), vec!["conflict.ts"]);
    let counts = model.counts();
    assert_eq!(
        (
            counts.all,
            counts.staged,
            counts.working,
            counts.untracked,
            counts.conflicted
        ),
        (5, 3, 4, 1, 1)
    );
    assert_eq!(model.all_change_paths().len(), 5);
    assert_eq!(GroupId::Unstaged.action_label("x"), "Stage x");
    assert_eq!(GroupId::Staged.action_all_label(), "Unstage all changes");
    assert_eq!(
        GroupId::Staged.directory_action_label("src"),
        "Unstage all changes in src"
    );
}

#[test]
fn empty_groups_are_hidden_and_clean_tree_shows_empty_state() {
    let mut model = GitStatusModel::new();
    assert_eq!(model.empty_state(), None);
    model.set_status(status(vec![]));
    assert!(model.groups().is_empty());
    assert_eq!(
        model.empty_state(),
        Some(("Working tree clean", "All changes have been committed"))
    );
    model.set_status(status(vec![file("a", " ", "M")]));
    assert_eq!(model.groups().len(), 1);
    assert_eq!(model.commit_hint(), Some("Stage files to enable commit."));
}

#[test]
fn scope_labels() {
    let counts = ChangeCounts {
        all: 3,
        working: 1,
        staged: 0,
        ..ChangeCounts::default()
    };
    assert_eq!(
        scope_button_text(ChangeScope::All, &counts, 0, 0, None),
        "All 3 files"
    );
    assert_eq!(
        scope_button_text(ChangeScope::Working, &counts, 0, 0, None),
        "Changed 1 file"
    );
    assert_eq!(
        scope_button_text(ChangeScope::Staged, &counts, 0, 0, None),
        "Staged 0 files"
    );
    assert_eq!(
        scope_button_text(ChangeScope::Turn, &counts, 2, 0, None),
        "Last turn 2 files"
    );
    assert_eq!(
        scope_button_text(ChangeScope::Branch, &counts, 0, 0, Some("src/x.ts")),
        "Branch · x.ts"
    );
}

#[test]
fn commit_rules() {
    let mut model = mixed();
    assert!(!model.actions().commit);
    assert_eq!(model.commit_paths(), Err(COMMIT_ERROR_NO_MESSAGE));
    model.set_commit_message("  fix  ");
    assert!(model.actions().commit);
    assert_eq!(
        model.commit_paths().unwrap(),
        vec!["A.md", "both.ts", "conflict.ts"]
    );
    model.set_commit_action(Some(CommitAction::Commit));
    let actions = model.actions();
    assert!(!actions.commit && !actions.edit_commit_message && actions.busy);
    assert_eq!(model.commit_button_label(), "Committing...");
    assert_eq!(model.commit_and_sync_button_label(), "Commit & sync");
    model.set_commit_action(None);
    // A pending stage blocks commit.
    assert!(model.request_move("/repo", &["src/b.ts"], IndexDirection::Stage));
    assert!(!model.actions().commit);

    let mut clean = GitStatusModel::new();
    clean.set_status(status(vec![file("a", " ", "M")]));
    clean.set_commit_message("x");
    assert_eq!(clean.commit_paths(), Err(COMMIT_ERROR_NOTHING_STAGED));
}

#[test]
fn optimistic_move_queue_and_rollback() {
    let mut model = mixed();
    assert!(model.request_move("/repo", &["new.ts", "src/b.ts"], IndexDirection::Stage));
    assert!(model.is_moving("new.ts"));
    assert_eq!(
        paths(&model.staged_entries()),
        vec!["A.md", "both.ts", "conflict.ts", "new.ts", "src/b.ts"]
    );
    assert!(model.request_move("/repo", &["A.md"], IndexDirection::Stage));
    let first = model.next_mutation().unwrap();
    assert_eq!(first.paths, vec!["new.ts", "src/b.ts", "A.md"]);
    assert!(model.next_mutation().is_none());
    // Failure restores the status from before the first move.
    assert!(!model.finish_mutation(&first, false));
    assert!(!model.has_pending_index_mutation());
    assert_eq!(
        paths(&model.unstaged_entries()),
        vec!["both.ts", "conflict.ts", "new.ts", "src/b.ts"]
    );
}

#[test]
fn stale_status_fetch_does_not_undo_an_optimistic_move() {
    // useGitStore.test.ts: "does not let an older status fetch undo an optimistic mutation"
    let mut model = mixed();
    let ticket = model.status_ticket();
    model.request_move("/repo", &["src/b.ts"], IndexDirection::Stage);
    assert!(!model.apply_status(ticket, status(vec![file("src/b.ts", " ", "M")])));
    assert!(model.staged_entries().iter().any(|f| f.path == "src/b.ts"));
    let fresh = model.status_ticket();
    assert!(model.apply_status(fresh, status(vec![file("src/b.ts", "M", " ")])));
}

#[test]
fn no_move_without_status() {
    // useGitStore.test.ts: "does nothing without status for optimistic moves"
    let mut model = GitStatusModel::new();
    assert!(!model.request_move("/repo", &["a"], IndexDirection::Stage));
    assert!(!model.has_pending_index_mutation());
}

#[test]
fn selection_follows_rows() {
    let mut model = mixed();
    assert!(!model.select("missing", GroupId::Staged));
    assert!(model.select("src/b.ts", GroupId::Unstaged));
    model.request_move("/repo", &["src/b.ts"], IndexDirection::Stage);
    assert_eq!(model.selection().unwrap().group, GroupId::Staged);
    model.set_status(status(vec![file("other", " ", "M")]));
    assert_eq!(model.selection(), None);

    let mut model = mixed();
    model.select_relative(1);
    assert_eq!(model.selection().unwrap().path, "A.md");
    model.select_relative(3);
    assert_eq!(
        model.selection().unwrap(),
        &Selection {
            path: "both.ts".into(),
            group: GroupId::Unstaged
        }
    );
    model.toggle_group(GroupId::Staged);
    model.select_relative(100);
    assert_eq!(model.selection().unwrap().path, "src/b.ts");
    model.clear_selection();
    model.select_relative(-1);
    assert_eq!(model.selection().unwrap().path, "src/b.ts");
}

#[test]
fn sync_view_matches_sync_actions() {
    let mut model = GitStatusModel::new();
    let mut s = status(vec![]);
    s.ahead = 2;
    s.behind = 1;
    model.set_status(s.clone());
    let view = model.sync_view();
    assert_eq!(view.tooltip, "No remotes configured");
    assert!(!view.enabled && !view.fetch_enabled);

    model.set_remotes(vec![origin()]);
    let view = model.sync_view();
    assert_eq!(view.counts, "↓1 ↑2");
    assert_eq!(view.label, "sync ↓1 ↑2");
    assert_eq!(view.tooltip, "Sync Changes (1 down, 2 up)");
    assert!(view.enabled && view.fetch_enabled);

    s.files = vec![file("a", " ", "M")];
    s.upstream_comparison = Some(Some(GitRemoteComparison {
        remote: "upstream".into(),
        branch: "main".into(),
        ahead: 0,
        behind: 0,
    }));
    model.set_status(s.clone());
    let view = model.sync_view();
    assert_eq!(view.tooltip, "Commit or stash your changes before syncing");
    assert!(!view.enabled && view.fetch_enabled);

    s.behind = 0;
    s.ahead = 0;
    model.set_status(s);
    assert_eq!(
        model.sync_view().tooltip,
        "Sync changes. Compared with upstream/main"
    );
    model.set_sync_action(Some(SyncAction::Fetch));
    let actions = model.actions();
    assert!(!actions.sync && !actions.fetch && actions.busy);
}

#[test]
fn operation_banner_strings() {
    let mut model = GitStatusModel::new();
    let mut s = status(vec![file("a.txt", "U", "U")]);
    s.merge_in_progress = Some(Some(GitMergeInProgress {
        head: "a0463ab".into(),
        message: "Merge branch 'side'".into(),
    }));
    model.set_status(s.clone());
    let banner = model.operation_banner().unwrap();
    assert_eq!(banner.title, "Merge in progress: 1 conflict");
    assert_eq!(banner.description, "Merging: Merge branch 'side'");
    assert_eq!(
        banner.hint,
        "Resolve conflicts, then continue the operation."
    );
    let actions = model.actions();
    assert!(actions.resolve_conflicts && actions.abort_operation && !actions.continue_operation);
    assert_eq!(model.conflict_files(), vec!["a.txt"]);

    s.merge_in_progress = Some(None);
    s.files = vec![];
    s.rebase_in_progress = Some(Some(GitRebaseInProgress {
        head_name: "side".into(),
        onto: "b788c7b".into(),
    }));
    model.set_status(s);
    let banner = model.operation_banner().unwrap();
    assert_eq!(banner.title, "Rebase in progress");
    assert_eq!(banner.description, "Rebasing side onto b788c7b");
    assert!(model.actions().continue_operation);
    model.set_operation_action(Some(OperationAction::Continue));
    assert!(!model.actions().continue_operation);

    let mut clean = GitStatusModel::new();
    clean.set_status(status(vec![]));
    assert_eq!(clean.operation_banner(), None);
}

#[test]
fn revert_rules_and_messages() {
    let mut model = mixed();
    assert!(model.can_revert("src/b.ts", GroupId::Unstaged));
    assert!(!model.can_revert("A.md", GroupId::Staged));
    assert!(model.begin_revert(&["src/b.ts"], false));
    assert!(!model.begin_revert(&["src/b.ts", "new.ts"], false));
    assert!(model.is_reverting("src/b.ts"));
    model.finish_revert(&["src/b.ts"]);
    assert!(model.begin_revert(&["a", "b"], true));
    assert!(!model.actions().revert_all);
    assert!(model.is_reverting("anything"));
    model.finish_revert(&["a", "b"]);
    assert!(model.actions().revert_all);

    assert_eq!(
        revert_all_description(1),
        "Revert 1 changed file? This cannot be undone."
    );
    assert_eq!(
        revert_all_description(4),
        "Revert 4 changed files? This cannot be undone."
    );
    assert_eq!(
        revert_folder_description(2, "src"),
        "This will discard local changes in 2 files under src."
    );
    assert_eq!(reverted_message(1, 0).as_deref(), Some("Reverted 1 file"));
    assert_eq!(reverted_message(3, 3), None);
    assert_eq!(
        reverted_message(3, 2).as_deref(),
        Some("Reverted 1 file, 2 failed")
    );
}

#[test]
fn sync_messages() {
    assert_eq!(
        sync_outcome_message(1, true, "origin"),
        "Pulled 1 file from origin and pushed to upstream"
    );
    assert_eq!(
        sync_outcome_message(2, false, "origin"),
        "Pulled 2 files from origin"
    );
    assert_eq!(sync_outcome_message(0, true, "origin"), "Pushed to origin");
    assert_eq!(
        sync_outcome_message(0, false, "origin"),
        "Already up to date"
    );
    assert_eq!(fetched_message("origin"), "Fetched from origin");
    assert_eq!(file_count_label(1), "1 file");
}

#[test]
fn non_repository_status() {
    let mut model = GitStatusModel::new();
    assert_eq!(model.is_git_repo(), None);
    model.set_status(GitStatus {
        is_git_repository: Some(false),
        ..GitStatus::default()
    });
    assert_eq!(model.is_git_repo(), Some(false));
}
