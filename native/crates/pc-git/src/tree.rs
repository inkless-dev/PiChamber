//! Folder tree for the changes list's tree view, ported from
//! `components/views/git/changesTree.ts`.

use std::collections::{BTreeMap, BTreeSet};

use crate::collate::locale_cmp;
use crate::model::GitStatusFile;

/// Indent per depth level in the React panel.
pub const TREE_INDENT_PX: f32 = 14.0;

/// One folder. `files` counts every file below it; `direct_files` only
/// those directly inside.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeDirectory {
    /// `src/lib` (no leading slash); `""` for the root.
    pub path: String,
    pub name: String,
    pub children: BTreeMap<String, TreeDirectory>,
    pub direct_files: Vec<GitStatusFile>,
    pub files: Vec<GitStatusFile>,
}

impl TreeDirectory {
    /// `dir:<path>`, the React row id.
    pub fn id(&self) -> String {
        format!("dir:{}", self.path)
    }
}

/// One visible row of the flattened tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow<'a> {
    Directory {
        depth: usize,
        directory: &'a TreeDirectory,
    },
    File {
        depth: usize,
        file: &'a GitStatusFile,
    },
}

impl TreeRow<'_> {
    /// Row key: `dir:<path>` or `file:<path>`.
    pub fn key(&self) -> String {
        match self {
            Self::Directory { directory, .. } => directory.id(),
            Self::File { file, .. } => format!("file:{}", normalize_path(&file.path)),
        }
    }

    pub fn depth(&self) -> usize {
        match self {
            Self::Directory { depth, .. } | Self::File { depth, .. } => *depth,
        }
    }
}

/// Backslashes to slashes, leading slashes dropped, trimmed.
pub fn normalize_path(value: &str) -> String {
    value
        .replace('\\', "/")
        .trim_start_matches('/')
        .trim()
        .to_owned()
}

/// `buildChangesTree`.
pub fn build_tree(entries: &[GitStatusFile]) -> TreeDirectory {
    let mut root = TreeDirectory::default();
    for file in entries {
        let normalized = normalize_path(&file.path);
        if normalized.is_empty() {
            continue;
        }
        let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
        let folders = &segments[..segments.len().saturating_sub(1)];
        root.files.push(file.clone());
        let mut current = &mut root;
        let mut current_path = String::new();
        for segment in folders {
            if !current_path.is_empty() {
                current_path.push('/');
            }
            current_path.push_str(segment);
            current = current
                .children
                .entry((*segment).to_owned())
                .or_insert_with(|| TreeDirectory {
                    path: current_path.clone(),
                    name: (*segment).to_owned(),
                    ..TreeDirectory::default()
                });
            current.files.push(file.clone());
        }
        current.direct_files.push(file.clone());
    }
    root
}

/// `flattenChangesTree`: folders first (by path), then files (by path),
/// descending only into folders in `expanded`.
pub fn flatten_tree<'a>(root: &'a TreeDirectory, expanded: &BTreeSet<String>) -> Vec<TreeRow<'a>> {
    fn walk<'a>(
        node: &'a TreeDirectory,
        depth: usize,
        expanded: &BTreeSet<String>,
        rows: &mut Vec<TreeRow<'a>>,
    ) {
        let mut folders: Vec<&TreeDirectory> = node.children.values().collect();
        folders.sort_by(|a, b| locale_cmp(&a.path, &b.path));
        for folder in folders {
            rows.push(TreeRow::Directory {
                depth,
                directory: folder,
            });
            if expanded.contains(&folder.path) {
                walk(folder, depth + 1, expanded, rows);
            }
        }
        let mut files: Vec<&GitStatusFile> = node.direct_files.iter().collect();
        files.sort_by(|a, b| locale_cmp(&a.path, &b.path));
        for file in files {
            rows.push(TreeRow::File { depth, file });
        }
    }
    let mut rows = Vec::new();
    walk(root, 0, expanded, &mut rows);
    rows
}

/// Top-level folder paths; the React panel expands these the first time
/// they appear.
pub fn top_level_folders(root: &TreeDirectory) -> Vec<String> {
    root.children.values().map(|d| d.path.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> GitStatusFile {
        GitStatusFile::new(path, " ", "M")
    }

    #[test]
    fn builds_and_flattens_with_folders_first() {
        let entries = vec![
            file("src/lib/b.ts"),
            file("README.md"),
            file("src/a.ts"),
            file("\\docs\\x.md"),
        ];
        let root = build_tree(&entries);
        assert_eq!(root.files.len(), 4);
        assert_eq!(root.children["src"].files.len(), 2);
        assert_eq!(root.children["src"].children["lib"].path, "src/lib");

        let collapsed = flatten_tree(&root, &BTreeSet::new());
        let keys: Vec<String> = collapsed.iter().map(TreeRow::key).collect();
        assert_eq!(keys, vec!["dir:docs", "dir:src", "file:README.md"]);

        let expanded: BTreeSet<String> = ["src".to_owned(), "src/lib".to_owned()].into();
        let rows = flatten_tree(&root, &expanded);
        let keys: Vec<(String, usize)> = rows.iter().map(|r| (r.key(), r.depth())).collect();
        assert_eq!(
            keys,
            vec![
                ("dir:docs".into(), 0),
                ("dir:src".into(), 0),
                ("dir:src/lib".into(), 1),
                ("file:src/lib/b.ts".into(), 2),
                ("file:src/a.ts".into(), 1),
                ("file:README.md".into(), 0),
            ]
        );
        assert_eq!(top_level_folders(&root), vec!["docs", "src"]);
    }
}
