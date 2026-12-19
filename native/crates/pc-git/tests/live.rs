//! Read-only checks against a running dev server. Only GET routes are
//! called; nothing in the repository changes.
//!
//! cargo test -p pc-git --test live -- --ignored
//!
//! `PC_TEST_BASE` (default `http://127.0.0.1:3902`, no password) and
//! `PC_GIT_TEST_REPO` (default `/root/pcdemo/repo`) pick the server and repo.

use pc_client::HttpClient;
use pc_git::*;

fn setup() -> (HttpClient, String) {
    let base = std::env::var("PC_TEST_BASE")
        .ok()
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:3902".to_owned());
    let repo = std::env::var("PC_GIT_TEST_REPO")
        .ok()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "/root/pcdemo/repo".to_owned());
    (HttpClient::new(base, None), repo)
}

#[test]
#[ignore = "needs a dev server (PC_TEST_BASE) and repo (PC_GIT_TEST_REPO)"]
fn live_read_only_status_branches_log_diff() {
    let (client, repo) = setup();
    assert!(
        client.git_check(&repo).unwrap(),
        "{repo} is not a repository"
    );

    let status = client.git_status(&repo, false).unwrap();
    assert!(status.is_repository());
    let current = status.current().expect("a current branch").to_owned();
    let mut model = GitStatusModel::new();
    model.set_status(status.clone());
    let counts = model.counts();
    eprintln!(
        "status: branch {current}, tracking {:?}, {} files ({} staged, {} changed, {} untracked, {} conflicted)",
        status.tracking(),
        counts.all,
        counts.staged,
        counts.working,
        counts.untracked,
        counts.conflicted,
    );
    for group in model.groups() {
        eprintln!(
            "  {} {}: {:?}",
            group.id.title(),
            group.entries.len(),
            group.paths()
        );
    }

    let light = client.git_status(&repo, true).unwrap();
    assert!(light.diff_stats.is_none());
    assert_eq!(light.files.len(), status.files.len());

    let branches = client.git_branches(&repo).unwrap();
    assert_eq!(branches.current, current);
    assert!(branches.all.contains(&current));
    eprintln!(
        "branches: local {:?}",
        branches::local_branches(&branches.all)
    );

    let log = client
        .git_log(
            &repo,
            &GitLogOptions {
                max_count: Some(25),
                ..GitLogOptions::default()
            },
        )
        .unwrap();
    let latest = log.latest.as_ref().expect("at least one commit");
    assert_eq!(log.all.first(), Some(latest));
    eprintln!(
        "log: {} shown of {}, latest {} {:?}",
        log.all.len(),
        log.total,
        &latest.hash[..7],
        latest.message
    );
    let files = client.git_commit_files(&repo, &latest.hash).unwrap();
    eprintln!("latest commit touches {} files", files.files.len());

    let mut diffs = 0;
    for file in model.entries() {
        let source = if status::is_working(file) {
            GitDiffSource::Unstaged
        } else {
            GitDiffSource::Staged
        };
        let diff = client
            .git_diff(
                &repo,
                &DiffQuery {
                    path: file.path.clone(),
                    source,
                    context_lines: None,
                },
            )
            .unwrap();
        assert!(
            diff.diff.contains(&file.path),
            "diff of {} names it",
            file.path
        );
        let head = client
            .git_diff(
                &repo,
                &DiffQuery {
                    path: file.path.clone(),
                    source: GitDiffSource::Head,
                    context_lines: None,
                },
            )
            .unwrap();
        assert!(!head.diff.is_empty());
        let sides = client
            .git_file_diff(&repo, &file.path, !status::is_working(file))
            .unwrap();
        assert_eq!(sides.path, file.path);
        diffs += 1;
    }
    eprintln!("diffs: {diffs} files, working tree and HEAD");

    client.git_remotes(&repo).unwrap();
    client.git_stashes(&repo).unwrap();
    assert!(!client.git_worktrees(&repo).unwrap().is_empty());
}
