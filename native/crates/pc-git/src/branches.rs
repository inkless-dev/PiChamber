//! Branch-list derivations from `components/views/git/useGitBranchScope.ts`.

use std::collections::BTreeMap;

use crate::collate::js_default_cmp;
use crate::model::GitRemote;

/// Local branch names from `branches.all`, sorted (`deriveLocalBranches`).
pub fn local_branches(all: &[String]) -> Vec<String> {
    let mut list: Vec<String> = all
        .iter()
        .filter(|b| !b.starts_with("remotes/"))
        .cloned()
        .collect();
    list.sort_by(|a, b| js_default_cmp(a, b));
    list
}

/// Remote-tracking branches as `<remote>/<branch>`, sorted
/// (`deriveRemoteBranches`).
pub fn remote_branches(all: &[String]) -> Vec<String> {
    let mut list: Vec<String> = all
        .iter()
        .filter_map(|b| b.strip_prefix("remotes/"))
        .map(str::to_owned)
        .collect();
    list.sort_by(|a, b| js_default_cmp(a, b));
    list
}

/// `deriveEffectiveRemotes`: the configured remotes, or when there are
/// none, remotes inferred from the tracking branch and remote branches
/// (falling back to `origin` when only a remote URL is known).
pub fn effective_remotes(
    remotes: &[GitRemote],
    remote_branches: &[String],
    tracking: Option<&str>,
    remote_url: Option<&str>,
) -> Vec<GitRemote> {
    if !remotes.is_empty() {
        return remotes.to_vec();
    }
    fn add(names: &mut Vec<String>, name: &str) {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(tracking) = tracking.map(str::trim).filter(|t| t.contains('/')) {
        add(&mut names, tracking.split('/').next().unwrap_or(tracking));
    }
    for branch in remote_branches {
        if let Some(slash) = branch.find('/').filter(|&i| i > 0) {
            add(&mut names, &branch[..slash]);
        }
    }
    if names.is_empty() && remote_url.is_some() {
        add(&mut names, "origin");
    }
    let url = remote_url.unwrap_or("").to_owned();
    names
        .into_iter()
        .map(|name| GitRemote {
            name,
            fetch_url: url.clone(),
            push_url: url.clone(),
        })
        .collect()
}

/// `deriveDefaultBranch`: the tracking remote's default, else `origin`'s.
pub fn default_branch(
    default_branches: Option<&BTreeMap<String, String>>,
    tracking: Option<&str>,
) -> Option<String> {
    let defaults = default_branches?;
    let tracking_remote = tracking.map(|t| t.trim().split('/').next().unwrap_or(""));
    tracking_remote
        .filter(|r| !r.is_empty())
        .and_then(|r| defaults.get(r))
        .or_else(|| defaults.get("origin"))
        .cloned()
}

/// `deriveUpdateTargetBranch`: `<remote>/<base>` when such a remote branch
/// exists (first remote wins), else the base itself.
pub fn update_target_branch(
    remotes: &[GitRemote],
    remote_branches: &[String],
    base_branch: Option<&str>,
) -> Option<String> {
    let base = base_branch.filter(|b| !b.is_empty())?;
    remotes
        .iter()
        .map(|remote| format!("{}/{base}", remote.name))
        .find(|candidate| remote_branches.contains(candidate))
        .or_else(|| Some(base.to_owned()))
}

/// The remote the sync button uses: the tracking branch's remote, else the
/// first remote (`GitUnifiedHeader`/`SyncActions`).
pub fn tracking_remote<'a>(
    remotes: &'a [GitRemote],
    tracking: Option<&str>,
) -> Option<&'a GitRemote> {
    let name = tracking.map(|t| t.split('/').next().unwrap_or(t));
    name.and_then(|n| remotes.iter().find(|r| r.name == n))
        .or_else(|| remotes.first())
}

/// The branch on `remote` that `tracking` follows (`origin/feat` on
/// `origin` gives `feat`), as `getPullOptions` sends it.
pub fn tracked_branch_on<'a>(tracking: Option<&'a str>, remote: &str) -> Option<&'a str> {
    tracking?.strip_prefix(remote)?.strip_prefix('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn remote(name: &str, url: &str) -> GitRemote {
        GitRemote {
            name: name.into(),
            fetch_url: url.into(),
            push_url: url.into(),
        }
    }

    // useGitBranchScope.test.ts (12 tests)

    #[test]
    fn local_branches_filter_remotes_and_sort() {
        let all = strings(&[
            "remotes/origin/main",
            "feat-b",
            "feat-a",
            "remotes/upstream/dev",
        ]);
        assert_eq!(local_branches(&all), strings(&["feat-a", "feat-b"]));
    }

    #[test]
    fn local_branches_handle_empty_input() {
        assert!(local_branches(&[]).is_empty());
    }

    #[test]
    fn remote_branches_strip_prefix_and_sort() {
        let all = strings(&["remotes/origin/main", "feat-b", "remotes/origin/dev"]);
        assert_eq!(
            remote_branches(&all),
            strings(&["origin/dev", "origin/main"])
        );
    }

    #[test]
    fn remote_branches_handle_empty_input() {
        assert!(remote_branches(&[]).is_empty());
    }

    #[test]
    fn effective_remotes_returns_configured_remotes() {
        let remotes = vec![remote("custom", "")];
        assert_eq!(
            effective_remotes(&remotes, &strings(&["origin/main"]), None, None),
            remotes
        );
    }

    #[test]
    fn effective_remotes_infers_from_tracking() {
        let url = "https://example.com/repo.git";
        assert_eq!(
            effective_remotes(&[], &[], Some("upstream/main"), Some(url)),
            vec![remote("upstream", url)]
        );
    }

    #[test]
    fn effective_remotes_falls_back_to_origin_with_url() {
        let url = "https://example.com/repo.git";
        assert_eq!(
            effective_remotes(&[], &[], None, Some(url)),
            vec![remote("origin", url)]
        );
    }

    #[test]
    fn default_branch_uses_tracking_remote() {
        let defaults: BTreeMap<String, String> = [
            ("origin".into(), "main".into()),
            ("upstream".into(), "dev".into()),
        ]
        .into();
        assert_eq!(
            default_branch(Some(&defaults), Some("upstream/feat")),
            Some("dev".into())
        );
    }

    #[test]
    fn default_branch_falls_back_to_origin() {
        let defaults: BTreeMap<String, String> = [("origin".into(), "main".into())].into();
        assert_eq!(default_branch(Some(&defaults), None), Some("main".into()));
    }

    #[test]
    fn update_target_finds_remote_branch() {
        let remotes = vec![remote("origin", "")];
        let branches = strings(&["origin/main", "origin/dev"]);
        assert_eq!(
            update_target_branch(&remotes, &branches, Some("main")),
            Some("origin/main".into())
        );
    }

    #[test]
    fn update_target_falls_back_to_base() {
        let remotes = vec![remote("origin", "")];
        let branches = strings(&["origin/dev"]);
        assert_eq!(
            update_target_branch(&remotes, &branches, Some("main")),
            Some("main".into())
        );
    }

    #[test]
    fn update_target_none_without_base() {
        assert_eq!(update_target_branch(&[], &[], None), None);
    }

    #[test]
    fn tracking_remote_and_branch() {
        let remotes = vec![remote("origin", ""), remote("upstream", "")];
        assert_eq!(
            tracking_remote(&remotes, Some("upstream/x")).unwrap().name,
            "upstream"
        );
        assert_eq!(tracking_remote(&remotes, None).unwrap().name, "origin");
        assert_eq!(tracking_remote(&[], None), None);
        assert_eq!(
            tracked_branch_on(Some("origin/feat/a"), "origin"),
            Some("feat/a")
        );
        assert_eq!(tracked_branch_on(Some("origin/feat"), "upstream"), None);
        assert_eq!(tracked_branch_on(Some("originx/feat"), "origin"), None);
    }
}
