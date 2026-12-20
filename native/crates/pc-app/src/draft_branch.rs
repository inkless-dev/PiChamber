//! Draft branch checkout decisions, ported from `useDraftBranchCheckout.ts`,
//! `draftBranchActiveSessions.ts`, `DraftBranchCheckoutDialog.tsx` and
//! `draftBranchCheckoutReceiptMatches`. No IO: the shell runs the async git
//! calls and feeds the results through these functions.
//!
//! The React runtime-key checks are left out. Native has one runtime per
//! connection, so a runtime switch drops the whole connection and the pending
//! checkout with it.

use std::collections::BTreeSet;

use pc_git::model::{GitBranches, GitStatus};

/// `DraftBranchIntent` without the runtime key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchIntent {
    pub directory: String,
    pub branch: String,
}

/// `DraftBranchCheckoutReceipt`: same fields as the intent it confirms.
pub type Receipt = BranchIntent;

/// `normalizePath`: forward slashes, upper-case drive letter, no trailing
/// slash. `None` for blank input or a path of only slashes.
pub fn normalize_path(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut replaced = trimmed.replace('\\', "/");
    let mut chars = replaced.chars();
    if let (Some(letter), Some(':')) = (chars.next(), chars.next())
        && letter.is_ascii_lowercase()
    {
        replaced.replace_range(..1, &letter.to_ascii_uppercase().to_string());
    }
    if replaced == "/" {
        return Some(replaced);
    }
    let stripped = if replaced.chars().count() > 1 {
        replaced.trim_end_matches('/')
    } else {
        replaced.as_str()
    };
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

/// `draftBranchCheckoutReceiptMatches`.
pub fn receipt_matches(intent: Option<&BranchIntent>, receipt: Option<&Receipt>) -> bool {
    let (Some(intent), Some(receipt)) = (intent, receipt) else {
        return false;
    };
    normalize_path(&intent.directory) == normalize_path(&receipt.directory)
        && intent.branch == receipt.branch
}

// ---------------------------------------------------------------- sessions

/// `DraftBranchActiveSession`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    pub id: String,
    pub title: Option<String>,
    pub directory: String,
}

impl ActiveSession {
    /// Row text in the dialog list.
    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or("Untitled session")
    }
}

/// `getActiveProjectSessions` ordering: by title (missing sorts as empty),
/// then id. Plain code-point order stands in for `localeCompare`, with a
/// case-insensitive pass first.
pub fn sort_active_sessions(sessions: &mut [ActiveSession]) {
    let key = |s: &ActiveSession| s.title.clone().unwrap_or_default();
    sessions.sort_by(|a, b| {
        let (ka, kb) = (key(a), key(b));
        ka.to_lowercase()
            .cmp(&kb.to_lowercase())
            .then_with(|| ka.cmp(&kb))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The owning-project search of `buildDraftBranchProjectDirectories`: the
/// selected project when it exists, else the project whose path is the
/// longest prefix of the target (first wins a tie). `projects` is
/// `(id, path)`. Returns the project's path as given.
pub fn owning_project_path<'a>(
    target_directory: &str,
    projects: &'a [(String, String)],
    selected_id: Option<&str>,
) -> Option<&'a str> {
    if let Some(id) = selected_id.filter(|id| !id.is_empty())
        && let Some((_, path)) = projects.iter().find(|(pid, _)| pid == id)
    {
        return Some(path);
    }
    let target = normalize_path(target_directory).unwrap_or_else(|| target_directory.to_owned());
    let mut best: Option<(&str, usize)> = None;
    for (_, path) in projects {
        let Some(normalized) = normalize_path(path) else {
            continue;
        };
        if target != normalized && !target.starts_with(&format!("{normalized}/")) {
            continue;
        }
        let len = normalized.chars().count();
        if best.is_none_or(|(_, best_len)| len > best_len) {
            best = Some((path, len));
        }
    }
    best.map(|(path, _)| path)
}

/// `buildDraftBranchProjectDirectories`: the target, the owning project's
/// path and that project's worktree paths, all normalized. The caller passes
/// only the owning project's worktrees.
pub fn project_directories(
    target_directory: &str,
    project_path: Option<&str>,
    worktree_paths: &[String],
) -> BTreeSet<String> {
    let target = normalize_path(target_directory).unwrap_or_else(|| target_directory.to_owned());
    let mut directories = BTreeSet::from([target]);
    let Some(project) = project_path.and_then(normalize_path) else {
        return directories;
    };
    directories.insert(project);
    directories.extend(worktree_paths.iter().filter_map(|p| normalize_path(p)));
    directories
}

/// `hasNewActiveSessions`.
pub fn has_new_active_sessions(reviewed: &[ActiveSession], latest: &[ActiveSession]) -> bool {
    latest
        .iter()
        .any(|session| !reviewed.iter().any(|seen| seen.id == session.id))
}

// ---------------------------------------------------------------- pending

/// `DraftBranchCheckoutDialogState['phase']`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
    Checking,
    RetryableError,
    TerminalError,
}

/// `DraftBranchCheckoutDialogState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub directory: String,
    pub branch: String,
    pub current_branch: Option<String>,
    pub project_label: String,
    pub changed_file_count: usize,
    pub active_sessions: Vec<ActiveSession>,
    pub active_sessions_changed: bool,
    pub phase: Phase,
    pub error: Option<String>,
}

/// Result of `request` before any dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preflight {
    /// Already on the branch: carry on and send.
    Ready,
    /// Show an error toast and stop.
    Toast(String),
    /// Ask the user first.
    Confirm(Pending),
}

fn trimmed(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn is_local_branch(branches: &GitBranches, branch: &str) -> bool {
    branches.all.iter().any(|b| b == branch) && !branch.starts_with("remotes/")
}

/// Last path segment, or the whole path when it has none.
fn fallback_label(directory: &str) -> &str {
    directory
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(directory)
}

/// The preflight half of `request`, after branches and light status loaded
/// and the intent was confirmed as still current.
pub fn preflight(
    intent: &BranchIntent,
    branches: &GitBranches,
    status: &GitStatus,
    project_label: Option<&str>,
    active_sessions: Vec<ActiveSession>,
) -> Preflight {
    if !is_local_branch(branches, &intent.branch) {
        return Preflight::Toast(format!("Local branch {} no longer exists.", intent.branch));
    }
    let attention = status
        .attention_reason
        .as_ref()
        .and_then(Option::as_deref)
        .filter(|reason| !reason.is_empty());
    if status.merge_in_progress().is_some()
        || status.rebase_in_progress().is_some()
        || attention.is_some()
    {
        let operation = attention.unwrap_or(if status.rebase_in_progress().is_some() {
            "rebase"
        } else {
            "merge"
        });
        return Preflight::Toast(format!(
            "Finish or abort the {operation} before switching branches."
        ));
    }
    let current = status
        .current()
        .and_then(trimmed)
        .or_else(|| trimmed(&branches.current))
        .map(str::to_owned);
    if current.as_deref() == Some(intent.branch.as_str()) {
        return Preflight::Ready;
    }
    let label = project_label
        .and_then(trimmed)
        .unwrap_or_else(|| fallback_label(&intent.directory));
    Preflight::Confirm(Pending {
        directory: intent.directory.clone(),
        branch: intent.branch.clone(),
        current_branch: current,
        project_label: label.to_owned(),
        changed_file_count: status.files.len(),
        active_sessions,
        active_sessions_changed: false,
        phase: Phase::Ready,
        error: None,
    })
}

// ---------------------------------------------------------------- confirm

/// `confirm` start: the dialog shows "Checking out...".
pub fn begin_checking(pending: &Pending) -> Pending {
    Pending {
        phase: Phase::Checking,
        active_sessions_changed: false,
        error: None,
        ..pending.clone()
    }
}

/// Whether `confirm` may start at all.
pub fn can_confirm(pending: &Pending) -> bool {
    !matches!(pending.phase, Phase::Checking | Phase::TerminalError)
}

/// The active-session recheck in `confirm`: `Some` is the dialog to show
/// again, with the new list for review. `None` means go on.
pub fn review_active_sessions(pending: &Pending, latest: Vec<ActiveSession>) -> Option<Pending> {
    has_new_active_sessions(&pending.active_sessions, &latest).then(|| Pending {
        active_sessions: latest,
        phase: Phase::Ready,
        active_sessions_changed: true,
        error: None,
        ..pending.clone()
    })
}

/// What to do after re-reading the branches inside `confirm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutPlan {
    /// Already on the branch: skip the checkout.
    Skip,
    /// Run a local-only checkout, expecting this current branch (`None`:
    /// detached).
    Checkout { expected_current: Option<String> },
    /// Stop with a terminal error.
    Terminal(String),
}

/// `confirm`'s checks against the latest branches.
pub fn plan_checkout(pending: &Pending, latest: &GitBranches) -> CheckoutPlan {
    let current = trimmed(&latest.current);
    let unchanged = current == pending.current_branch.as_deref();
    if !unchanged && current != Some(pending.branch.as_str()) {
        return CheckoutPlan::Terminal(format!(
            "The current branch changed to {}. Press Send again to review it.",
            current.unwrap_or("detached HEAD")
        ));
    }
    if !is_local_branch(latest, &pending.branch) {
        return CheckoutPlan::Terminal(format!(
            "Local branch {} no longer exists.",
            pending.branch
        ));
    }
    if current == Some(pending.branch.as_str()) {
        CheckoutPlan::Skip
    } else {
        CheckoutPlan::Checkout {
            expected_current: current.map(str::to_owned),
        }
    }
}

/// Checks the checkout answer's `currentBranch`. `Err` is a terminal message.
pub fn verify_checkout(pending: &Pending, result_current: Option<&str>) -> Result<(), String> {
    if result_current == Some(pending.branch.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "Git did not confirm checkout of {}.",
            pending.branch
        ))
    }
}

/// The catch block of `confirm`.
///
/// `terminal`: the error carried the `terminal` flag. `branch_changed_code`:
/// the server answered `BRANCH_CHANGED`. `current_after_failure`: the current
/// branch read after the failure; the outer `None` means that read failed.
pub fn failure(
    pending: &Pending,
    raw_message: &str,
    terminal: bool,
    branch_changed_code: bool,
    current_after_failure: Option<Option<String>>,
) -> Pending {
    let switched = current_after_failure
        .as_ref()
        .is_some_and(|current| current.as_deref() == Some(pending.branch.as_str()));
    let unknown = current_after_failure.is_none();
    let is_terminal = terminal || branch_changed_code || switched || unknown;
    let message = if switched {
        format!(
            "Git switched to {}, but reported an error: {raw_message} Review the repository, then press Send again.",
            pending.branch
        )
    } else {
        raw_message.to_owned()
    };
    Pending {
        phase: if is_terminal {
            Phase::TerminalError
        } else {
            Phase::RetryableError
        },
        error: Some(message),
        ..pending.clone()
    }
}

// ---------------------------------------------------------------- copy

impl Pending {
    pub fn is_checking(&self) -> bool {
        self.phase == Phase::Checking
    }

    pub fn is_terminal(&self) -> bool {
        self.phase == Phase::TerminalError
    }

    pub fn title(&self) -> &'static str {
        if self.is_terminal() {
            "Branch checkout needs attention"
        } else {
            "Check out branch?"
        }
    }

    pub fn description(&self) -> String {
        format!(
            "PiChamber will check out \"{}\" in \"{}\" before creating the session. This changes the files used by every session and terminal in this folder.",
            self.branch, self.project_label
        )
    }

    /// `None` when no other session is active.
    pub fn active_sessions_heading(&self) -> Option<String> {
        match self.active_sessions.len() {
            0 => None,
            1 => Some("Another session is active in this project".to_owned()),
            n => Some(format!("{n} other sessions are active in this project")),
        }
    }

    pub fn interrupt_line(&self) -> &'static str {
        "Switching branches may interrupt sessions using this folder or conflict with work in a related worktree."
    }

    /// Shown when `active_sessions_changed`.
    pub fn sessions_changed_line(&self) -> Option<&'static str> {
        self.active_sessions_changed
            .then_some("The active session list changed. Review it before continuing.")
    }

    pub fn changed_files_line(&self) -> Option<String> {
        match self.changed_file_count {
            0 => None,
            1 => Some(
                "This folder has 1 uncommitted file. Git may block the checkout if it conflicts."
                    .to_owned(),
            ),
            n => Some(format!(
                "This folder has {n} uncommitted files. Git may block the checkout if they conflict."
            )),
        }
    }

    pub fn cancel_label(&self) -> &'static str {
        if self.is_terminal() {
            "Close"
        } else {
            "Cancel"
        }
    }

    /// `None` when terminal: there is no confirm button.
    pub fn confirm_label(&self) -> Option<&'static str> {
        match self.phase {
            Phase::TerminalError => None,
            Phase::Checking => Some("Checking out..."),
            Phase::RetryableError => Some("Try again"),
            Phase::Ready => Some("Check out and send"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_git::model::{GitMergeInProgress, GitRebaseInProgress, GitStatusFile};

    fn intent(branch: &str) -> BranchIntent {
        BranchIntent {
            directory: "/work/app".into(),
            branch: branch.into(),
        }
    }

    fn branches(all: &[&str], current: &str) -> GitBranches {
        GitBranches {
            all: all.iter().map(|b| (*b).to_owned()).collect(),
            current: current.into(),
            ..Default::default()
        }
    }

    fn status(current: Option<&str>, files: usize) -> GitStatus {
        GitStatus {
            current: Some(current.map(str::to_owned)),
            files: (0..files)
                .map(|i| GitStatusFile::new(format!("f{i}"), " ", "M"))
                .collect(),
            ..Default::default()
        }
    }

    fn session(id: &str, title: Option<&str>) -> ActiveSession {
        ActiveSession {
            id: id.into(),
            title: title.map(str::to_owned),
            directory: "/work/app".into(),
        }
    }

    fn pending() -> Pending {
        match preflight(
            &intent("feature"),
            &branches(&["main", "feature"], "main"),
            &status(Some("main"), 0),
            Some("App"),
            Vec::new(),
        ) {
            Preflight::Confirm(p) => p,
            other => panic!("expected confirm, got {other:?}"),
        }
    }

    // ---- preflight

    #[test]
    fn preflight_missing_branch_toasts() {
        let got = preflight(
            &intent("gone"),
            &branches(&["main"], "main"),
            &status(Some("main"), 0),
            None,
            Vec::new(),
        );
        assert_eq!(
            got,
            Preflight::Toast("Local branch gone no longer exists.".into())
        );
    }

    #[test]
    fn preflight_remote_branch_toasts() {
        let got = preflight(
            &intent("remotes/origin/x"),
            &branches(&["main", "remotes/origin/x"], "main"),
            &status(Some("main"), 0),
            None,
            Vec::new(),
        );
        assert_eq!(
            got,
            Preflight::Toast("Local branch remotes/origin/x no longer exists.".into())
        );
    }

    #[test]
    fn preflight_blocks_merge_rebase_and_attention() {
        let b = branches(&["main", "feature"], "main");
        let mut s = status(Some("main"), 0);
        s.merge_in_progress = Some(Some(GitMergeInProgress {
            head: "abc".into(),
            message: "m".into(),
        }));
        assert_eq!(
            preflight(&intent("feature"), &b, &s, None, Vec::new()),
            Preflight::Toast("Finish or abort the merge before switching branches.".into())
        );
        s.rebase_in_progress = Some(Some(GitRebaseInProgress {
            head_name: "x".into(),
            onto: "y".into(),
        }));
        assert_eq!(
            preflight(&intent("feature"), &b, &s, None, Vec::new()),
            Preflight::Toast("Finish or abort the rebase before switching branches.".into())
        );
        s.attention_reason = Some(Some("cherry-pick".into()));
        assert_eq!(
            preflight(&intent("feature"), &b, &s, None, Vec::new()),
            Preflight::Toast("Finish or abort the cherry-pick before switching branches.".into())
        );
    }

    #[test]
    fn preflight_ready_when_already_on_branch() {
        let got = preflight(
            &intent("feature"),
            &branches(&["main", "feature"], "main"),
            &status(Some(" feature "), 3),
            None,
            Vec::new(),
        );
        assert_eq!(got, Preflight::Ready);
    }

    #[test]
    fn preflight_falls_back_to_branches_current() {
        let got = preflight(
            &intent("feature"),
            &branches(&["main", "feature"], "feature"),
            &status(None, 0),
            None,
            Vec::new(),
        );
        assert_eq!(got, Preflight::Ready);
    }

    #[test]
    fn preflight_confirm_fields_and_label_fallback() {
        let p = preflight(
            &BranchIntent {
                directory: "C:\\code\\app\\".into(),
                branch: "feature".into(),
            },
            &branches(&["main", "feature"], "main"),
            &status(Some("main"), 2),
            Some("  "),
            vec![session("s1", None)],
        );
        let Preflight::Confirm(p) = p else {
            panic!("expected confirm")
        };
        assert_eq!(p.project_label, "app");
        assert_eq!(p.current_branch.as_deref(), Some("main"));
        assert_eq!(p.changed_file_count, 2);
        assert_eq!(p.active_sessions.len(), 1);
        assert_eq!(p.phase, Phase::Ready);
        assert!(p.error.is_none() && !p.active_sessions_changed);
        assert_eq!(pending().project_label, "App");
    }

    // ---- confirm decisions

    #[test]
    fn begin_checking_clears_error_and_flag() {
        let mut p = pending();
        p.error = Some("x".into());
        p.active_sessions_changed = true;
        let c = begin_checking(&p);
        assert_eq!(c.phase, Phase::Checking);
        assert!(c.error.is_none() && !c.active_sessions_changed);
        assert!(can_confirm(&p));
        assert!(!can_confirm(&c));
    }

    #[test]
    fn review_sessions_only_on_new_ids() {
        let mut p = pending();
        p.active_sessions = vec![session("a", None)];
        assert!(review_active_sessions(&p, vec![session("a", None)]).is_none());
        let again =
            review_active_sessions(&p, vec![session("a", None), session("b", None)]).unwrap();
        assert_eq!(again.active_sessions.len(), 2);
        assert_eq!(again.phase, Phase::Ready);
        assert!(again.active_sessions_changed);
    }

    #[test]
    fn plan_checks_out_with_expected_current() {
        let plan = plan_checkout(&pending(), &branches(&["main", "feature"], "main"));
        assert_eq!(
            plan,
            CheckoutPlan::Checkout {
                expected_current: Some("main".into())
            }
        );
    }

    #[test]
    fn plan_skips_when_already_on_branch() {
        let plan = plan_checkout(&pending(), &branches(&["main", "feature"], "feature"));
        assert_eq!(plan, CheckoutPlan::Skip);
    }

    #[test]
    fn plan_terminal_when_current_changed() {
        let plan = plan_checkout(&pending(), &branches(&["main", "feature", "dev"], "dev"));
        assert_eq!(
            plan,
            CheckoutPlan::Terminal(
                "The current branch changed to dev. Press Send again to review it.".into()
            )
        );
        let detached = plan_checkout(&pending(), &branches(&["main", "feature"], ""));
        assert_eq!(
            detached,
            CheckoutPlan::Terminal(
                "The current branch changed to detached HEAD. Press Send again to review it."
                    .into()
            )
        );
    }

    #[test]
    fn plan_terminal_when_branch_missing() {
        let plan = plan_checkout(&pending(), &branches(&["main"], "main"));
        assert_eq!(
            plan,
            CheckoutPlan::Terminal("Local branch feature no longer exists.".into())
        );
    }

    #[test]
    fn plan_detached_start_expects_none() {
        let mut p = pending();
        p.current_branch = None;
        let plan = plan_checkout(&p, &branches(&["main", "feature"], ""));
        assert_eq!(
            plan,
            CheckoutPlan::Checkout {
                expected_current: None
            }
        );
    }

    #[test]
    fn verify_checkout_needs_matching_current() {
        let p = pending();
        assert!(verify_checkout(&p, Some("feature")).is_ok());
        let msg = "Git did not confirm checkout of feature.".to_owned();
        assert_eq!(verify_checkout(&p, Some("main")), Err(msg.clone()));
        assert_eq!(verify_checkout(&p, None), Err(msg));
    }

    // ---- failure

    #[test]
    fn failure_plain_error_is_retryable() {
        let f = failure(&pending(), "boom", false, false, Some(Some("main".into())));
        assert_eq!(f.phase, Phase::RetryableError);
        assert_eq!(f.error.as_deref(), Some("boom"));
    }

    #[test]
    fn failure_terminal_flag_and_code() {
        let a = failure(&pending(), "x", true, false, Some(Some("main".into())));
        assert_eq!(a.phase, Phase::TerminalError);
        let b = failure(&pending(), "x", false, true, Some(None));
        assert_eq!(b.phase, Phase::TerminalError);
        assert_eq!(b.error.as_deref(), Some("x"));
    }

    #[test]
    fn failure_switched_anyway_message() {
        let f = failure(
            &pending(),
            "hook failed.",
            false,
            false,
            Some(Some("feature".into())),
        );
        assert_eq!(f.phase, Phase::TerminalError);
        assert_eq!(
            f.error.as_deref(),
            Some(
                "Git switched to feature, but reported an error: hook failed. Review the repository, then press Send again."
            )
        );
    }

    #[test]
    fn failure_unknown_current_is_terminal() {
        let f = failure(&pending(), "boom", false, false, None);
        assert_eq!(f.phase, Phase::TerminalError);
        assert_eq!(f.error.as_deref(), Some("boom"));
    }

    // ---- sessions and directories

    #[test]
    fn new_active_sessions_detected_by_id() {
        let reviewed = [session("a", None), session("b", None)];
        assert!(!has_new_active_sessions(&reviewed, &[session("b", None)]));
        assert!(!has_new_active_sessions(&reviewed, &[]));
        assert!(has_new_active_sessions(&reviewed, &[session("c", None)]));
    }

    #[test]
    fn sessions_sort_by_title_then_id() {
        let mut list = vec![
            session("3", Some("beta")),
            session("2", Some("Alpha")),
            session("1", None),
            session("0", Some("beta")),
        ];
        sort_active_sessions(&mut list);
        let ids: Vec<_> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "0", "3"]);
    }

    fn projects() -> Vec<(String, String)> {
        vec![
            ("outer".into(), "/work".into()),
            ("inner".into(), "/work/app/".into()),
            ("other".into(), "/work/app-two".into()),
        ]
    }

    #[test]
    fn owning_project_is_longest_prefix() {
        let p = projects();
        assert_eq!(
            owning_project_path("/work/app/src", &p, None),
            Some("/work/app/")
        );
        assert_eq!(owning_project_path("/work/appx", &p, None), Some("/work"));
        assert_eq!(owning_project_path("/elsewhere", &p, None), None);
    }

    #[test]
    fn selected_project_wins_over_prefix() {
        let p = projects();
        assert_eq!(
            owning_project_path("/work/app/src", &p, Some("other")),
            Some("/work/app-two")
        );
        assert_eq!(
            owning_project_path("/work/app/src", &p, Some("missing")),
            Some("/work/app/")
        );
    }

    #[test]
    fn project_directories_normalize_and_add_worktrees() {
        let dirs = project_directories(
            "/work/app/src/",
            Some("/work/app/"),
            &["/work/wt-a/".into(), "  ".into(), "C:\\wt\\b".into()],
        );
        let want: BTreeSet<String> = ["/work/app/src", "/work/app", "/work/wt-a", "C:/wt/b"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(dirs, want);
    }

    #[test]
    fn project_directories_without_project_is_target_only() {
        let dirs = project_directories("/work/app//", None, &["/work/wt".into()]);
        assert_eq!(dirs, BTreeSet::from(["/work/app".to_owned()]));
    }

    #[test]
    fn normalize_path_cases() {
        assert_eq!(normalize_path("  "), None);
        assert_eq!(normalize_path("///"), None);
        assert_eq!(normalize_path("/").as_deref(), Some("/"));
        assert_eq!(normalize_path("c:\\a\\b\\").as_deref(), Some("C:/a/b"));
        assert_eq!(normalize_path("abc:def").as_deref(), Some("abc:def"));
    }

    #[test]
    fn receipt_compares_normalized_directory_and_branch() {
        let a = intent("feature");
        let mut b = intent("feature");
        b.directory = "/work/app/".into();
        assert!(receipt_matches(Some(&a), Some(&b)));
        b.branch = "main".into();
        assert!(!receipt_matches(Some(&a), Some(&b)));
        assert!(!receipt_matches(Some(&a), None));
        assert!(!receipt_matches(None, Some(&a)));
    }

    // ---- copy

    #[test]
    fn copy_for_each_phase() {
        let mut p = pending();
        assert_eq!(p.title(), "Check out branch?");
        assert_eq!(p.cancel_label(), "Cancel");
        assert_eq!(p.confirm_label(), Some("Check out and send"));
        assert_eq!(
            p.description(),
            "PiChamber will check out \"feature\" in \"App\" before creating the session. This changes the files used by every session and terminal in this folder."
        );
        p.phase = Phase::Checking;
        assert_eq!(p.confirm_label(), Some("Checking out..."));
        p.phase = Phase::RetryableError;
        assert_eq!(p.confirm_label(), Some("Try again"));
        p.phase = Phase::TerminalError;
        assert_eq!(p.title(), "Branch checkout needs attention");
        assert_eq!(p.cancel_label(), "Close");
        assert_eq!(p.confirm_label(), None);
    }

    #[test]
    fn copy_session_heading_plural() {
        let mut p = pending();
        assert_eq!(p.active_sessions_heading(), None);
        assert_eq!(p.sessions_changed_line(), None);
        p.active_sessions = vec![session("a", None)];
        assert_eq!(
            p.active_sessions_heading().as_deref(),
            Some("Another session is active in this project")
        );
        p.active_sessions.push(session("b", Some("Fix")));
        p.active_sessions_changed = true;
        assert_eq!(
            p.active_sessions_heading().as_deref(),
            Some("2 other sessions are active in this project")
        );
        assert_eq!(
            p.sessions_changed_line(),
            Some("The active session list changed. Review it before continuing.")
        );
        assert_eq!(p.active_sessions[0].label(), "Untitled session");
        assert_eq!(p.active_sessions[1].label(), "Fix");
        assert!(
            p.interrupt_line()
                .starts_with("Switching branches may interrupt")
        );
    }

    #[test]
    fn copy_changed_files_plural() {
        let mut p = pending();
        assert_eq!(p.changed_files_line(), None);
        p.changed_file_count = 1;
        assert_eq!(
            p.changed_files_line().as_deref(),
            Some("This folder has 1 uncommitted file. Git may block the checkout if it conflicts.")
        );
        p.changed_file_count = 4;
        assert_eq!(
            p.changed_files_line().as_deref(),
            Some(
                "This folder has 4 uncommitted files. Git may block the checkout if they conflict."
            )
        );
    }
}
