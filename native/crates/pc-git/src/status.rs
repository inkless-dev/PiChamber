//! Pure rules over status rows, ported from the React Git panel:
//! - predicates: `components/views/git/gitStatusPredicates.ts`;
//! - change descriptors: `gitChangeDescriptors.ts`;
//! - conflicts: `GitView.tsx` `conflictCount` and `isConflictStatusCode`;
//! - optimistic stage/unstage: `stores/git/gitStatusAnalysis.ts`
//!   (`toStagedStatusFile`, `toUnstagedStatusFile`, `isCleanStatusFile`)
//!   and `useGitStore.moveStatusPathsOptimistically`.

use std::collections::BTreeSet;

use crate::model::{GitStatus, GitStatusFile};

/// Has a staged change: a non-blank index column other than `?`.
pub fn is_staged(file: &GitStatusFile) -> bool {
    let index = file.index.trim();
    !index.is_empty() && index != "?"
}

/// Has a working-tree change (untracked counts).
pub fn is_working(file: &GitStatusFile) -> bool {
    !file.working_dir.trim().is_empty() || file.index.trim() == "?"
}

pub fn is_staged_only(file: &GitStatusFile) -> bool {
    is_staged(file) && !is_working(file)
}

/// Added or untracked in either column.
pub fn is_new(file: &GitStatusFile) -> bool {
    let index = file.index.trim();
    let working = file.working_dir.trim();
    index == "A" || working == "A" || index == "?" || working == "?"
}

/// Untracked (`??`).
pub fn is_untracked(file: &GitStatusFile) -> bool {
    file.index.trim() == "?" || file.working_dir.trim() == "?"
}

/// Unmerged, as `GitView`'s `conflictCount` counts it: `U` in either
/// column, both added (`AA`) or both deleted (`DD`).
pub fn is_conflicted(file: &GitStatusFile) -> bool {
    let (index, working) = (file.index.as_str(), file.working_dir.as_str());
    index == "U"
        || working == "U"
        || (index == "A" && working == "A")
        || (index == "D" && working == "D")
}

fn is_conflict_code(value: &str) -> bool {
    value.trim() == "U"
}

/// Both columns blank.
pub fn is_clean(file: &GitStatusFile) -> bool {
    file.index.trim().is_empty() && file.working_dir.trim().is_empty()
}

/// Colour role of a change mark (the React panel's CSS variable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeTone {
    /// `--status-info`: untracked, renamed, copied.
    Info,
    /// `--status-success`: new.
    Success,
    /// `--status-error`: deleted.
    Error,
    /// `--status-warning`: modified.
    Warning,
}

/// The letter, tone and label a change row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeDescriptor {
    pub code: &'static str,
    pub tone: ChangeTone,
    pub description: &'static str,
}

const fn descriptor(
    code: &'static str,
    tone: ChangeTone,
    description: &'static str,
) -> ChangeDescriptor {
    ChangeDescriptor {
        code,
        tone,
        description,
    }
}

const UNTRACKED: ChangeDescriptor = descriptor("?", ChangeTone::Info, "Untracked file");
const ADDED: ChangeDescriptor = descriptor("A", ChangeTone::Success, "New file");
const DELETED: ChangeDescriptor = descriptor("D", ChangeTone::Error, "Deleted file");
const RENAMED: ChangeDescriptor = descriptor("R", ChangeTone::Info, "Renamed file");
const COPIED: ChangeDescriptor = descriptor("C", ChangeTone::Info, "Copied file");
const MODIFIED: ChangeDescriptor = descriptor("M", ChangeTone::Warning, "Modified file");

/// `describeGitChange`: the staged letter wins unless it is `?`; unknown
/// letters (including `U`) read as modified.
pub fn describe_change(file: &GitStatusFile) -> ChangeDescriptor {
    let index = file.index.trim();
    let working = file.working_dir.trim();
    let symbol = if !index.is_empty() && index != "?" {
        index.chars().next()
    } else {
        working.chars().next().or_else(|| index.chars().next())
    };
    match symbol {
        Some('?') => UNTRACKED,
        Some('A') => ADDED,
        Some('D') => DELETED,
        Some('R') => RENAMED,
        Some('C') => COPIED,
        _ => MODIFIED,
    }
}

/// Stage or unstage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexDirection {
    Stage,
    Unstage,
}

/// `toStagedStatusFile`: what the row looks like once staged. Conflicted
/// rows are returned unchanged.
pub fn to_staged(file: &GitStatusFile) -> GitStatusFile {
    let index = file.index.trim();
    let working = file.working_dir.trim();
    if is_conflict_code(index) || is_conflict_code(working) {
        return file.clone();
    }
    let next_index = if index == "?" || working == "?" {
        "A"
    } else if !index.is_empty() {
        index
    } else if !working.is_empty() {
        working
    } else {
        " "
    };
    GitStatusFile::new(file.path.clone(), next_index, " ")
}

/// `toUnstagedStatusFile`: what the row looks like once unstaged. A staged
/// new file goes back to untracked.
pub fn to_unstaged(file: &GitStatusFile) -> GitStatusFile {
    let index = file.index.trim();
    let working = file.working_dir.trim();
    if is_conflict_code(index) || is_conflict_code(working) {
        return file.clone();
    }
    let next_working = if !working.is_empty() {
        working
    } else if index == "A" || index == "?" {
        "?"
    } else if !index.is_empty() {
        index
    } else {
        " "
    };
    GitStatusFile::new(file.path.clone(), " ", next_working)
}

/// `moveStatusPathsOptimistically`: a copy of `status` with `paths` moved
/// to the staged or unstaged side; rows that become clean are dropped and
/// `isClean` follows. `None` when nothing changes. Diff stats are kept.
pub fn move_paths(
    status: &GitStatus,
    paths: &[&str],
    direction: IndexDirection,
) -> Option<GitStatus> {
    let wanted: BTreeSet<&str> = paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let mut changed = false;
    let mut files = Vec::with_capacity(status.files.len());
    for file in &status.files {
        if !wanted.contains(file.path.as_str()) {
            files.push(file.clone());
            continue;
        }
        let next = match direction {
            IndexDirection::Stage => to_staged(file),
            IndexDirection::Unstage => to_unstaged(file),
        };
        if next != *file {
            changed = true;
        }
        if is_clean(&next) {
            changed = true;
        } else {
            files.push(next);
        }
    }
    if !changed {
        return None;
    }
    let mut next = status.clone();
    next.is_clean = Some(files.is_empty());
    next.files = files;
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(index: &str, working: &str) -> GitStatusFile {
        GitStatusFile::new("file.ts", index, working)
    }

    // gitStatusPredicates.test.ts (4 tests)

    #[test]
    fn separates_staged_and_working_changes() {
        assert!(is_staged(&file("M", " ")));
        assert!(is_working(&file(" ", "M")));
        assert!(!is_staged(&file(" ", "M")));
    }

    #[test]
    fn identifies_files_whose_only_changes_are_staged() {
        assert!(is_staged_only(&file("M", " ")));
        assert!(is_staged_only(&file("A", "")));
        assert!(!is_staged_only(&file("M", "M")));
        assert!(!is_staged_only(&file(" ", "M")));
        assert!(!is_staged_only(&file("?", "?")));
    }

    #[test]
    fn treats_untracked_files_as_working_and_new_not_staged() {
        let untracked = file("?", "?");
        assert!(is_working(&untracked));
        assert!(is_new(&untracked));
        assert!(!is_staged(&untracked));
    }

    #[test]
    fn recognizes_added_files_from_either_status_column() {
        assert!(is_new(&file("A", " ")));
        assert!(is_new(&file(" ", "A")));
        assert!(!is_new(&file("M", " ")));
    }

    // gitChangeDescriptors.test.ts (4 tests)

    #[test]
    fn describes_untracked_files_accurately() {
        let d = describe_change(&file("?", "?"));
        assert_eq!(d.code, "?");
        assert_eq!(d.description, "Untracked file");
        assert_eq!(d.tone, ChangeTone::Info);
    }

    #[test]
    fn describes_added_deleted_renamed_and_copied_files() {
        assert_eq!(describe_change(&file("A", " ")).description, "New file");
        assert_eq!(describe_change(&file("D", " ")).description, "Deleted file");
        assert_eq!(describe_change(&file("R", " ")).description, "Renamed file");
        assert_eq!(describe_change(&file("C", " ")).description, "Copied file");
    }

    #[test]
    fn prioritizes_staged_index_over_working_tree_when_not_untracked() {
        assert_eq!(describe_change(&file("M", "D")).code, "M");
    }

    #[test]
    fn falls_back_to_working_tree_or_modified_for_unknown_symbols() {
        assert_eq!(describe_change(&file(" ", "M")).code, "M");
        assert_eq!(describe_change(&file("X", " ")).code, "M");
    }

    // GitView conflictCount

    #[test]
    fn conflicts_match_git_view_count() {
        assert!(is_conflicted(&file("U", "U")));
        assert!(is_conflicted(&file("A", "U")));
        assert!(is_conflicted(&file("A", "A")));
        assert!(is_conflicted(&file("D", "D")));
        assert!(!is_conflicted(&file("A", " ")));
        assert!(!is_conflicted(&file("M", "M")));
    }

    // useGitStore.test.ts optimistic moves (9 tests)

    fn status(files: Vec<GitStatusFile>) -> GitStatus {
        GitStatus {
            current: Some(Some("main".into())),
            tracking: Some(None),
            is_clean: Some(files.is_empty()),
            files,
            ..GitStatus::default()
        }
    }

    #[test]
    fn optimistically_stages_modified_files_and_preserves_untouched_rows() {
        let untouched = GitStatusFile::new("README.md", " ", "M");
        let before = status(vec![
            GitStatusFile::new("src/index.ts", " ", "M"),
            untouched.clone(),
        ]);
        let after = move_paths(&before, &["src/index.ts"], IndexDirection::Stage).unwrap();
        assert_eq!(
            after.files,
            vec![GitStatusFile::new("src/index.ts", "M", " "), untouched]
        );
    }

    #[test]
    fn optimistically_stages_untracked_files_as_added_files() {
        let before = status(vec![GitStatusFile::new("new-file.ts", "?", "?")]);
        let after = move_paths(&before, &["new-file.ts"], IndexDirection::Stage).unwrap();
        assert_eq!(
            after.files,
            vec![GitStatusFile::new("new-file.ts", "A", " ")]
        );
    }

    #[test]
    fn optimistically_unstages_staged_files() {
        let before = status(vec![GitStatusFile::new("src/index.ts", "M", " ")]);
        let after = move_paths(&before, &["src/index.ts"], IndexDirection::Unstage).unwrap();
        assert_eq!(
            after.files,
            vec![GitStatusFile::new("src/index.ts", " ", "M")]
        );
    }

    #[test]
    fn optimistically_unstages_staged_added_files_back_to_untracked() {
        let before = status(vec![GitStatusFile::new("new-file.ts", "A", " ")]);
        let after = move_paths(&before, &["new-file.ts"], IndexDirection::Unstage).unwrap();
        assert_eq!(
            after.files,
            vec![GitStatusFile::new("new-file.ts", " ", "?")]
        );
    }

    #[test]
    fn keeps_conflicted_files_unchanged_during_optimistic_moves() {
        let before = status(vec![GitStatusFile::new("conflict.ts", "U", "U")]);
        assert_eq!(
            move_paths(&before, &["conflict.ts"], IndexDirection::Stage),
            None
        );
    }

    #[test]
    fn preserves_diff_stats_during_optimistic_moves() {
        let mut before = status(vec![GitStatusFile::new("src/index.ts", " ", "M")]);
        before.diff_stats = Some(
            [(
                "src/index.ts".to_owned(),
                crate::model::DiffStat {
                    insertions: 2,
                    deletions: 1,
                },
            )]
            .into(),
        );
        let after = move_paths(&before, &["src/index.ts"], IndexDirection::Stage).unwrap();
        assert_eq!(after.diff_stats, before.diff_stats);
    }

    #[test]
    fn does_nothing_when_optimistic_move_has_no_matching_path() {
        let before = status(vec![GitStatusFile::new("src/index.ts", " ", "M")]);
        assert_eq!(
            move_paths(&before, &["missing.ts"], IndexDirection::Stage),
            None
        );
    }

    #[test]
    fn does_nothing_without_paths() {
        // The React "no status" case lives in GitStatusModel (no status, no move).
        let before = status(vec![GitStatusFile::new("src/index.ts", " ", "M")]);
        assert_eq!(move_paths(&before, &["  "], IndexDirection::Stage), None);
    }

    #[test]
    fn removes_entries_that_become_clean_during_optimistic_moves() {
        let before = status(vec![GitStatusFile::new("clean.ts", " ", " ")]);
        let after = move_paths(&before, &["clean.ts"], IndexDirection::Stage).unwrap();
        assert!(after.files.is_empty());
        assert_eq!(after.is_clean, Some(true));
    }
}
