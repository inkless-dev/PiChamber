//! Every captured response in `tests/fixtures/` decodes into its model and
//! encodes back to the same JSON (key order aside), so no field is lost,
//! renamed or invented. See `tests/fixtures/README.md` for their origin.

use std::path::PathBuf;

use pc_git::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn roundtrip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let text = fixture(name);
    let wire: serde_json::Value = serde_json::from_str(&text).unwrap();
    let typed: T = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(back, wire, "{name} did not round-trip");
    typed
}

#[test]
fn dev_server_captures_round_trip() {
    assert!(roundtrip::<GitCheckResponse>("check.json").is_git_repository);
    let status: GitStatus = roundtrip("status.json");
    assert_eq!(
        status.current(),
        Some("feature/session-sidebar-branch-labels")
    );
    assert_eq!(status.tracking(), None);
    assert!(status.diff_stats.is_some());
    let light: GitStatus = roundtrip("status_light.json");
    assert!(light.diff_stats.is_none());
    let non_repo: GitStatus = roundtrip("status_non_repo.json");
    assert!(!non_repo.is_repository());
    assert_eq!(non_repo.current, None);
    let branches: GitBranches = roundtrip("branches.json");
    assert!(branches.branches["main"].linked_work_tree == Some(false));
    roundtrip::<GitLogResponse>("log.json");
    roundtrip::<GitLogResponse>("log_all.json");
    for name in ["diff_unstaged.json", "diff_staged.json", "diff_head.json"] {
        assert!(
            roundtrip::<GitDiffResponse>(name)
                .diff
                .starts_with("diff --git")
        );
    }
    roundtrip::<GitFileDiffResponse>("file_diff.json");
    assert!(roundtrip::<Vec<GitRemote>>("remotes.json").is_empty());
    roundtrip::<GitStashList>("stashes.json");
    let worktrees: GitWorktreeList = roundtrip("worktrees.json");
    assert!(worktrees.worktrees[0].is_primary);
    roundtrip::<MergeConflictDetails>("conflict_details.json");
    assert_eq!(roundtrip::<GitRemoteUrl>("remote_url.json").url, None);
    roundtrip::<GitCommitFilesResponse>("commit_files.json");
    roundtrip::<CommitFileDiffResponse>("commit_file_diff.json");
    roundtrip::<GitWorktreeBootstrapStatus>("bootstrap_status.json");
}

#[test]
fn service_captures_round_trip() {
    let mixed: GitStatus = roundtrip("svc_status_mixed.json");
    assert_eq!(
        mixed.diff_stat("old.txt => new.txt"),
        Some(DiffStat::default())
    );
    roundtrip::<GitStatus>("svc_status_mixed_light.json");
    let ahead: GitStatus = roundtrip("svc_status_ahead.json");
    assert_eq!((ahead.tracking(), ahead.ahead), (Some("origin/main"), 1));
    assert_eq!(roundtrip::<GitStatus>("svc_status_behind.json").behind, 1);
    let merge: GitStatus = roundtrip("svc_status_merge_conflict.json");
    assert_eq!(merge.merge_in_progress().unwrap().head, "a0463ab");
    let rebase: GitStatus = roundtrip("svc_status_rebase_conflict.json");
    assert_eq!(rebase.current(), Some("HEAD"));
    assert_eq!(rebase.rebase_in_progress().unwrap().head_name, "side");

    roundtrip::<GitDiffResponse>("svc_diff_untracked.json");
    assert!(roundtrip::<GitFileDiffResponse>("svc_file_diff_binary.json").is_binary);
    let commit: GitCommitResult = roundtrip("svc_commit.json");
    assert_eq!(commit.summary.changes, 4);

    let push: GitPushResult = roundtrip("svc_push.json");
    assert!(push.pushed.is_empty() && push.git_ref.is_null());
    let push_new: GitPushResult = roundtrip("svc_push_new_branch.json");
    assert_eq!(push_new.pushed[0].new, Some(true));
    let pull: GitPullResult = roundtrip("svc_pull.json");
    assert_eq!((pull.files.len(), pull.insertions.total()), (1, 1));
    assert!(roundtrip::<GitSuccess>("svc_fetch.json").success);

    let stash: GitStashPushResult = roundtrip("svc_stash_push.json");
    assert!(stash.created);
    assert!(!roundtrip::<GitStashPushResult>("svc_stash_push_empty.json").created);
    let list: GitStashList = roundtrip("svc_stash_list.json");
    assert_eq!(list.stashes[0].stash_ref, "stash@{0}");
    assert_eq!(
        roundtrip::<GitStashFileCounts>("svc_stash_counts.json").counts["stash@{0}"],
        1
    );
    for name in [
        "svc_stash_apply.json",
        "svc_stash_pop.json",
        "svc_stash_drop.json",
    ] {
        roundtrip::<GitStashRefResult>(name);
    }

    roundtrip::<GitBranchResult>("svc_create_branch.json");
    roundtrip::<GitBranchResult>("svc_rename_branch.json");
    roundtrip::<GitSuccess>("svc_delete_branch.json");
    let branches: GitBranches = roundtrip("svc_branches.json");
    assert_eq!(
        branches.default_branches.as_ref().unwrap()["origin"],
        "main"
    );
    assert_eq!(
        roundtrip::<Vec<GitRemote>>("svc_remotes.json")[0].name,
        "origin"
    );
    let checkout: CheckoutBranchResponse = roundtrip("svc_checkout.json");
    assert_eq!(checkout.previous_branch.as_deref(), Some("feature/x"));
    roundtrip::<GitLogResponse>("svc_log.json");
    roundtrip::<GitLogResponse>("svc_log_all.json");
    roundtrip::<GitCommitFilesResponse>("svc_commit_files.json");
    roundtrip::<Vec<GitWorktree>>("svc_worktrees.json");

    let conflict: GitOperationResult = roundtrip("svc_merge_conflict.json");
    assert!(conflict.has_conflict());
    roundtrip::<GitOperationResult>("svc_continue_merge_conflict.json");
    roundtrip::<GitOperationResult>("svc_rebase_conflict.json");
    assert!(!roundtrip::<GitOperationResult>("svc_merge_clean.json").has_conflict());
    roundtrip::<GitSuccess>("svc_abort_merge.json");
    roundtrip::<GitSuccess>("svc_abort_rebase.json");
    let details: MergeConflictDetails = roundtrip("svc_conflict_details_merge.json");
    assert_eq!(details.unmerged_files, vec!["a.txt"]);
}

#[test]
fn every_fixture_is_covered() {
    // A new capture must get a round-trip line above.
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let source = include_str!("roundtrip.rs");
    let replay = include_str!("replay.rs");
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        assert!(
            source.contains(&format!("\"{name}\"")) || replay.contains(&format!("\"{name}\"")),
            "{name} has no test"
        );
    }
}

#[test]
fn model_groups_a_real_mixed_status() {
    let status: GitStatus = serde_json::from_str(&fixture("svc_status_mixed.json")).unwrap();
    let mut model = GitStatusModel::new();
    model.set_status(status);
    let groups = model.groups();
    let names = |g: &ChangeGroup<'_>| g.entries.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    assert_eq!(groups[0].id, GroupId::Staged);
    assert_eq!(names(&groups[0]), vec!["b.txt", "new.txt"]);
    assert_eq!(groups[1].id, GroupId::Unstaged);
    assert_eq!(
        names(&groups[1]),
        vec![
            "a.txt",
            "b.txt",
            "bin.dat",
            "gone.txt",
            "src/lib/untracked.ts"
        ]
    );
    let counts = model.counts();
    assert_eq!(
        (counts.all, counts.staged, counts.working, counts.untracked),
        (6, 2, 5, 2)
    );
    assert_eq!(
        describe_change(groups[0].entries[1]).description,
        "Renamed file"
    );
    assert_eq!(
        describe_change(groups[1].entries[3]).description,
        "Deleted file"
    );
    assert_eq!(
        model.diff_stat("a.txt"),
        Some(DiffStat {
            insertions: 1,
            deletions: 1
        })
    );

    let conflict: GitStatus =
        serde_json::from_str(&fixture("svc_status_merge_conflict.json")).unwrap();
    model.set_status(conflict);
    let banner = model.operation_banner().unwrap();
    assert_eq!(banner.title, "Merge in progress: 1 conflict");
    assert_eq!(banner.description, "Merging: Merge branch 'side'");
}
