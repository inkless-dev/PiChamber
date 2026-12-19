//! Git decoration of the file tree: per-file status marks and folder
//! badges, ported from `fileTreeStatus.ts` with its unit tests.
//!
//! The input is the Git panel's status list; [`GitChange`] carries only the
//! three fields the tree reads, so this crate does not depend on `pc-git`
//! (map `GitStatusFile` into it).

use std::collections::{HashMap, HashSet};

use crate::path::to_root_relative_path;

/// A changed file: the repository-relative path and git's two status
/// columns (`working_dir` is the second one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChange {
    pub path: String,
    pub index: char,
    pub working_dir: char,
}

/// The mark shown on a file row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMark {
    GitAdded,
    GitDeleted,
    GitModified,
    /// Open in a tab and unchanged.
    Open,
}

/// Counts shown on a folder row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderBadge {
    pub modified: usize,
    pub added: usize,
}

/// `classifyGitFileStatus`: `A`/`?` added, `D` deleted, `M` modified, in
/// that precedence; anything else none.
pub fn classify_git_change(change: &GitChange) -> Option<FileMark> {
    if change.index == 'A' || change.working_dir == '?' {
        Some(FileMark::GitAdded)
    } else if change.index == 'D' {
        Some(FileMark::GitDeleted)
    } else if change.index == 'M' || change.working_dir == 'M' {
        Some(FileMark::GitModified)
    } else {
        None
    }
}

/// Per-snapshot index: build once per status snapshot, then answer every
/// row in O(1).
#[derive(Debug)]
pub struct FileTreeStatusIndex {
    root: String,
    open: HashSet<String>,
    by_path: HashMap<String, GitChange>,
    ancestors: HashMap<String, FolderBadge>,
    total: FolderBadge,
    has_git: bool,
}

impl FileTreeStatusIndex {
    /// `createFileTreeStatusIndex`. `git` is `None` before the first status
    /// arrives (no folder badges then, unlike an empty list).
    pub fn new(root: &str, open_paths: &[String], git: Option<&[GitChange]>) -> Self {
        let mut by_path = HashMap::new();
        let mut ancestors: HashMap<String, FolderBadge> = HashMap::new();
        let mut total = FolderBadge::default();
        for change in git.unwrap_or(&[]) {
            by_path
                .entry(change.path.clone())
                .or_insert_with(|| change.clone());
            // Independent predicates: a staged add with edits counts as both.
            let modified = usize::from(change.index == 'M' || change.working_dir == 'M');
            let added = usize::from(change.index == 'A' || change.working_dir == '?');
            if modified + added == 0 {
                continue;
            }
            total.modified += modified;
            total.added += added;
            let parts: Vec<&str> = change.path.split('/').collect();
            for depth in 1..parts.len() {
                let ancestor = parts[..depth].join("/");
                if ancestor.is_empty() {
                    continue;
                }
                let entry = ancestors.entry(ancestor).or_default();
                entry.modified += modified;
                entry.added += added;
            }
        }
        Self {
            root: root.to_owned(),
            open: open_paths.iter().cloned().collect(),
            by_path,
            ancestors,
            total,
            has_git: git.is_some(),
        }
    }

    /// A git change beats "open" (open files already show as tabs).
    pub fn file_mark(&self, path: &str) -> Option<FileMark> {
        if !self.by_path.is_empty()
            && let Some(mark) = self
                .by_path
                .get(&to_root_relative_path(path, &self.root))
                .and_then(classify_git_change)
        {
            return Some(mark);
        }
        self.open.contains(path).then_some(FileMark::Open)
    }

    pub fn folder_badge(&self, dir_path: &str) -> Option<FolderBadge> {
        if !self.has_git {
            return None;
        }
        let relative = to_root_relative_path(dir_path, &self.root);
        if relative.is_empty() {
            return (self.total.modified + self.total.added > 0).then_some(self.total);
        }
        self.ancestors.get(&relative).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/repo";

    fn change(path: &str, index: char, working_dir: char) -> GitChange {
        GitChange {
            path: path.into(),
            index,
            working_dir,
        }
    }

    #[test]
    fn code_precedence() {
        let c = |i, w| classify_git_change(&change("a", i, w));
        assert_eq!(c('A', ' '), Some(FileMark::GitAdded));
        assert_eq!(c(' ', '?'), Some(FileMark::GitAdded));
        assert_eq!(c('D', ' '), Some(FileMark::GitDeleted));
        assert_eq!(c('M', ' '), Some(FileMark::GitModified));
        assert_eq!(c(' ', 'M'), Some(FileMark::GitModified));
        assert_eq!(c(' ', ' '), None);
        assert_eq!(c('A', 'M'), Some(FileMark::GitAdded));
    }

    #[test]
    fn git_beats_open_open_marks_unchanged_and_first_duplicate_wins() {
        let git = [
            change("a.ts", 'M', ' '),
            change("a.ts", 'A', ' '),
            change("b.ts", 'M', ' '),
        ];
        let open = vec!["/repo/b.ts".to_string(), "/repo/c.ts".to_string()];
        let index = FileTreeStatusIndex::new(ROOT, &open, Some(&git));
        assert_eq!(index.file_mark("/repo/b.ts"), Some(FileMark::GitModified));
        assert_eq!(index.file_mark("/repo/c.ts"), Some(FileMark::Open));
        assert_eq!(index.file_mark("/repo/a.ts"), Some(FileMark::GitModified));
        assert_eq!(index.file_mark("/repo/missing.ts"), None);
    }

    #[test]
    fn badges_stay_independent_across_every_code_pair() {
        for staged in [' ', 'A', 'M', 'D', '?', 'R'] {
            for working in [' ', 'A', 'M', 'D', '?', 'R'] {
                let modified = usize::from(staged == 'M' || working == 'M');
                let added = usize::from(staged == 'A' || working == '?');
                let expected = (modified + added > 0).then_some(FolderBadge { modified, added });
                let git = [change("src/nested/a.ts", staged, working)];
                let index = FileTreeStatusIndex::new(ROOT, &[], Some(&git));
                assert_eq!(index.folder_badge("/repo/src/nested"), expected);
                assert_eq!(index.folder_badge("/repo/src"), expected);
                assert_eq!(index.folder_badge(""), expected);
            }
        }
    }

    #[test]
    fn counts_segment_boundary_ancestors_and_ignores_deleted_only() {
        let git = [
            change("src/a.ts", 'M', ' '),
            change("src/nested/b.ts", 'A', ' '),
            change("src2/c.ts", 'M', ' '),
            change("src/gone.ts", 'D', ' '),
        ];
        let index = FileTreeStatusIndex::new(ROOT, &[], Some(&git));
        assert_eq!(
            index.folder_badge("/repo/src"),
            Some(FolderBadge {
                modified: 1,
                added: 1
            })
        );
        assert_eq!(
            index.folder_badge("/repo/src/nested"),
            Some(FolderBadge {
                modified: 0,
                added: 1
            })
        );
        assert_eq!(
            index.folder_badge("/repo/src2"),
            Some(FolderBadge {
                modified: 1,
                added: 0
            })
        );
        assert_eq!(index.folder_badge("/repo/nothing"), None);
    }

    #[test]
    fn outside_root_self_and_missing_snapshots_answer_none() {
        let git = [change("src/a.ts", 'M', ' ')];
        let index = FileTreeStatusIndex::new(ROOT, &[], Some(&git));
        assert_eq!(index.folder_badge("/elsewhere/dir"), None);
        assert_eq!(index.folder_badge(ROOT), None);
        let empty = FileTreeStatusIndex::new(ROOT, &[], None);
        assert_eq!(empty.file_mark("/repo/a.ts"), None);
        assert_eq!(empty.folder_badge("/repo/src"), None);
    }
}
