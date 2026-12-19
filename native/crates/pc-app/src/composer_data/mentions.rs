//! `@` file mentions: what to search for and how the rows are laid out.
//!
//! Ports `components/chat/FileMentionAutocomplete.tsx` (query normalization,
//! the two searches, recent files, row order) and
//! `composer/attachments/filePaths.ts` (`toProjectRelativeMentionPath`).
//!
//! Row order is directories, then recent files, then search hits. The
//! selection index in the popup counts across all three.

use std::time::Duration;

use pc_client::api_composer::FileSearch;
use pc_protocol::composer::{FileSearchHit, FileSearchKind};

/// `useDebouncedValue(searchQuery, 180)`: wait this long after the last
/// keystroke before searching.
pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(180);
/// File search `limit`.
pub const FILE_SEARCH_LIMIT: u32 = 80;
/// Directory search `limit`.
pub const DIRECTORY_SEARCH_LIMIT: u32 = 20;
/// Rows kept from the file search, after removing recent files.
pub const MAX_FILE_ROWS: usize = 15;
/// Rows kept from the directory search.
pub const MAX_DIRECTORY_ROWS: usize = 10;
/// Recent files shown.
pub const MAX_RECENT_ROWS: usize = 6;

/// The query sent to the server: trimmed, a leading `./` and leading slashes
/// removed, lowercased. An empty result means no search (the popup shows only
/// recent files).
pub fn normalize_file_query(raw: &str) -> String {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
    trimmed.trim_start_matches('/').to_lowercase()
}

/// The directory and file searches the popup runs for `normalized_query`
/// (from [`normalize_file_query`], non-empty). Hidden files are included;
/// `show_gitignored` is the Files view's "show gitignored" setting.
pub fn mention_searches<'a>(
    directory: &'a str,
    normalized_query: &'a str,
    show_gitignored: bool,
) -> [FileSearch<'a>; 2] {
    let base = |limit, kind| FileSearch {
        directory,
        query: normalized_query,
        limit,
        kind,
        include_hidden: true,
        respect_gitignore: !show_gitignored,
    };
    [
        base(FILE_SEARCH_LIMIT, FileSearchKind::File),
        base(DIRECTORY_SEARCH_LIMIT, FileSearchKind::Directory),
    ]
}

/// Project root for relative paths: the active project's path or the chat's
/// directory, with backslashes turned to `/` and trailing slashes dropped.
pub fn project_root(active_project_path: Option<&str>, current_directory: &str) -> Option<String> {
    let candidate = active_project_path
        .filter(|p| !p.is_empty())
        .unwrap_or(current_directory);
    if candidate.is_empty() {
        return None;
    }
    Some(
        candidate
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_owned(),
    )
}

/// `toProjectRelativeMentionPath`.
pub fn to_project_relative_mention_path(absolute: &str, root: &str) -> String {
    let path = absolute.replace('\\', "/").trim().to_owned();
    let root = root.replace('\\', "/").trim_end_matches('/').to_owned();
    if root.is_empty() || path == root {
        return path;
    }
    path.strip_prefix(&format!("{root}/"))
        .map_or(path.clone(), str::to_owned)
}

/// What a mention inserts for `hit` (`handleFileSelect`): the trimmed
/// `relativePath`, else the root-relative path, else the name.
pub fn mention_path(hit: &FileSearchHit, root: &str) -> String {
    let relative = hit.relative_path.trim();
    if !relative.is_empty() {
        return relative.to_owned();
    }
    let derived = to_project_relative_mention_path(&hit.path, root);
    if derived.is_empty() {
        hit.name.clone()
    } else {
        derived
    }
}

/// The `recentFiles` memo: the Files view's selected tab, then open tabs
/// newest first, de-duplicated, filtered by a case-insensitive substring of
/// the relative path, at most [`MAX_RECENT_ROWS`]. `query` is the trimmed
/// query (not [`normalize_file_query`]'s output: React filters with the raw
/// one).
pub fn recent_files(
    selected_path: Option<&str>,
    open_paths: &[String],
    root: Option<&str>,
    query: &str,
) -> Vec<FileSearchHit> {
    let Some(root) = root else {
        return Vec::new();
    };
    let query_lower = query.trim().to_lowercase();
    let ordered = selected_path
        .into_iter()
        .chain(open_paths.iter().rev().map(String::as_str))
        .filter(|p| !p.is_empty());
    let mut seen: Vec<&str> = Vec::new();
    let mut rows = Vec::new();
    for path in ordered {
        if seen.contains(&path) {
            continue;
        }
        seen.push(path);
        let prefix = format!("{root}/");
        let relative = path.strip_prefix(&prefix).unwrap_or(path);
        if !query_lower.is_empty() && !relative.to_lowercase().contains(&query_lower) {
            continue;
        }
        if rows.len() == MAX_RECENT_ROWS {
            break;
        }
        rows.push(recent_hit(path, &prefix));
    }
    rows
}

fn recent_hit(path: &str, root_prefix: &str) -> FileSearchHit {
    let normalized = path.replace('\\', "/");
    let name = normalized
        .split('/')
        .rfind(|s| !s.is_empty())
        .unwrap_or(&normalized)
        .to_owned();
    let relative = normalized
        .strip_prefix(root_prefix)
        .unwrap_or(&normalized)
        .to_owned();
    let extension = name
        .contains('.')
        .then(|| name.rsplit('.').next().unwrap_or("").to_lowercase());
    FileSearchHit {
        name,
        path: normalized,
        relative_path: relative,
        extension,
    }
}

/// The popup's three row groups.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MentionRows {
    pub directories: Vec<FileSearchHit>,
    pub recent: Vec<FileSearchHit>,
    pub files: Vec<FileSearchHit>,
}

impl MentionRows {
    pub fn len(&self) -> usize {
        self.directories.len() + self.recent.len() + self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The row at the popup's selection index (directories, recent, files).
    pub fn get(&self, index: usize) -> Option<&FileSearchHit> {
        let d = self.directories.len();
        let r = self.recent.len();
        if index < d {
            self.directories.get(index)
        } else if index < d + r {
            self.recent.get(index - d)
        } else {
            self.files.get(index - d - r)
        }
    }

    /// Which group a row belongs to; directories render with a folder mark.
    pub fn is_directory(&self, index: usize) -> bool {
        index < self.directories.len()
    }
}

/// Cap and de-duplicate the search results: directories to
/// [`MAX_DIRECTORY_ROWS`], files drop anything already in `recent` and are
/// capped at [`MAX_FILE_ROWS`].
pub fn compose_mention_rows(
    directories: Vec<FileSearchHit>,
    recent: Vec<FileSearchHit>,
    files: Vec<FileSearchHit>,
) -> MentionRows {
    let files = files
        .into_iter()
        .filter(|f| !recent.iter().any(|r| r.path == f.path))
        .take(MAX_FILE_ROWS)
        .collect();
    MentionRows {
        directories: directories.into_iter().take(MAX_DIRECTORY_ROWS).collect(),
        recent,
        files,
    }
}

/// Wrap the selection index like the popup's arrow keys (`(i + 1) % total`).
pub fn step_selection(current: usize, total: usize, forward: bool) -> usize {
    if total == 0 {
        0
    } else if forward {
        (current + 1) % total
    } else {
        (current + total - 1) % total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, relative: &str) -> FileSearchHit {
        FileSearchHit {
            name: path.rsplit('/').next().unwrap().to_owned(),
            path: path.to_owned(),
            relative_path: relative.to_owned(),
            extension: None,
        }
    }

    #[test]
    fn query_normalization() {
        assert_eq!(normalize_file_query("  ./Src/Main "), "src/main");
        assert_eq!(normalize_file_query("//etc"), "etc");
        assert_eq!(normalize_file_query("./"), "");
        assert_eq!(normalize_file_query("   "), "");
    }

    #[test]
    fn searches_match_react_parameters() {
        let [files, dirs] = mention_searches("/p", "ma", false);
        assert_eq!((files.limit, files.kind), (80, FileSearchKind::File));
        assert_eq!((dirs.limit, dirs.kind), (20, FileSearchKind::Directory));
        assert!(files.include_hidden && files.respect_gitignore);
        let [files, _] = mention_searches("/p", "ma", true);
        assert!(!files.respect_gitignore);
    }

    #[test]
    fn root_and_relative_paths() {
        assert_eq!(
            project_root(Some("C:\\work\\app\\"), "/x").as_deref(),
            Some("C:/work/app")
        );
        assert_eq!(project_root(None, "/x/").as_deref(), Some("/x"));
        assert_eq!(project_root(Some(""), "").as_deref(), None);
        assert_eq!(
            to_project_relative_mention_path("/r/a/b.rs", "/r"),
            "a/b.rs"
        );
        assert_eq!(to_project_relative_mention_path("/o/b.rs", "/r"), "/o/b.rs");
        assert_eq!(to_project_relative_mention_path("/r", "/r"), "/r");
        assert_eq!(to_project_relative_mention_path("/r/a", ""), "/r/a");
    }

    #[test]
    fn mention_path_prefers_relative_then_derived_then_name() {
        assert_eq!(
            mention_path(&hit("/r/a.rs", " src/a.rs "), "/r"),
            "src/a.rs"
        );
        assert_eq!(mention_path(&hit("/r/dir/a.rs", ""), "/r"), "dir/a.rs");
        let mut h = hit("", "");
        h.name = "a.rs".into();
        assert_eq!(mention_path(&h, "/r"), "a.rs");
    }

    #[test]
    fn recent_files_order_dedupe_filter_and_cap() {
        let open: Vec<String> = ["/r/a.rs", "/r/b.TS", "/r/c.md"]
            .into_iter()
            .map(String::from)
            .collect();
        let rows = recent_files(Some("/r/b.TS"), &open, Some("/r"), "");
        let paths: Vec<_> = rows.iter().map(|r| r.relative_path.as_str()).collect();
        assert_eq!(paths, ["b.TS", "c.md", "a.rs"]);
        assert_eq!(rows[0].name, "b.TS");
        assert_eq!(rows[0].extension.as_deref(), Some("ts"));

        let rows = recent_files(None, &open, Some("/r"), "  MD");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].relative_path, "c.md");

        assert!(recent_files(None, &open, None, "").is_empty());

        let many: Vec<String> = (0..9).map(|i| format!("/r/f{i}.rs")).collect();
        assert_eq!(recent_files(None, &many, Some("/r"), "").len(), 6);
    }

    #[test]
    fn rows_compose_cap_and_index_across_groups() {
        let dirs: Vec<_> = (0..12).map(|i| hit(&format!("/r/d{i}"), "d")).collect();
        let recent = vec![hit("/r/a.rs", "a.rs")];
        let files: Vec<_> = std::iter::once(hit("/r/a.rs", "a.rs"))
            .chain((0..20).map(|i| hit(&format!("/r/f{i}.rs"), "f")))
            .collect();
        let rows = compose_mention_rows(dirs, recent, files);
        assert_eq!(rows.directories.len(), 10);
        assert_eq!(rows.files.len(), 15);
        assert!(rows.files.iter().all(|f| f.path != "/r/a.rs"));
        assert_eq!(rows.len(), 26);
        assert_eq!(rows.get(9).unwrap().path, "/r/d9");
        assert_eq!(rows.get(10).unwrap().path, "/r/a.rs");
        assert_eq!(rows.get(11).unwrap().path, "/r/f0.rs");
        assert!(rows.get(26).is_none());
        assert!(rows.is_directory(9) && !rows.is_directory(10));
    }

    #[test]
    fn selection_wraps() {
        assert_eq!(step_selection(2, 3, true), 0);
        assert_eq!(step_selection(0, 3, false), 2);
        assert_eq!(step_selection(0, 0, true), 0);
    }
}
