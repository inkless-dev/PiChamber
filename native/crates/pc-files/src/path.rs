//! Path rules of the Files view, ported from `filesViewModel.ts` and
//! `fileTreeStatus.ts` (`toRootRelativePath`), with the unit tests of
//! `filesViewModel.test.ts` and `fileTreeStatus.test.ts`.
//!
//! Paths are `/`-separated strings in the server's path space. Windows
//! drive paths (`C:/x`) compare case-insensitively.

/// `normalizePath`: backslashes to `/`, runs of `/` collapsed (a leading
/// `//` UNC prefix is kept), trailing `/` dropped except for the roots `/`
/// and `C:/`.
pub fn normalize_path(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let raw = value.replace('\\', "/");
    let had_unc_prefix = raw.starts_with("//");
    let mut normalized = String::with_capacity(raw.len());
    let mut last_slash = false;
    for c in raw.chars() {
        if c == '/' {
            if !last_slash {
                normalized.push('/');
            }
            last_slash = true;
        } else {
            normalized.push(c);
            last_slash = false;
        }
    }
    // A UNC prefix (`//server/share`) survives the collapse as `//`.
    if had_unc_prefix && !normalized.starts_with("//") {
        normalized.insert(0, '/');
    }
    let is_unix_root = normalized == "/";
    if !is_unix_root && !is_drive_root(&normalized) {
        while normalized.ends_with('/') {
            normalized.pop();
        }
    }
    normalized
}

/// `^[A-Za-z]:/$`.
fn is_drive_root(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

/// `^[A-Za-z]:/` prefix.
fn has_drive_prefix(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

/// `^[A-Za-z]:$`.
fn is_drive_letter(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// `isAbsolutePath`.
pub fn is_absolute_path(value: &str) -> bool {
    value.starts_with('/') || has_drive_prefix(value)
}

/// `toComparablePath`: drive paths compare case-insensitively.
pub fn to_comparable_path(value: &str) -> String {
    if has_drive_prefix(value) {
        value.to_lowercase()
    } else {
        value.to_owned()
    }
}

/// `isPathWithinRoot`: the path is the root or a segment-boundary child.
pub fn is_path_within_root(path: &str, root: &str) -> bool {
    let root = normalize_path(root);
    let path = normalize_path(path);
    if root.is_empty() || path.is_empty() {
        return false;
    }
    let comparable_root = to_comparable_path(&root);
    let comparable_path = to_comparable_path(&path);
    let prefix = if comparable_root.ends_with('/') {
        comparable_root.clone()
    } else {
        format!("{comparable_root}/")
    };
    comparable_path == comparable_root || comparable_path.starts_with(&prefix)
}

/// `getParentDirectoryPath`.
pub fn parent_directory_path(path: &str) -> String {
    let normalized = normalize_path(path);
    if normalized.is_empty() {
        return String::new();
    }
    if normalized == "/" || is_drive_root(&normalized) {
        return normalized;
    }
    let Some(last_slash) = normalized.rfind('/') else {
        return normalized;
    };
    if last_slash == 0 {
        return "/".to_owned();
    }
    let parent = &normalized[..last_slash];
    if is_drive_letter(parent) {
        return format!("{parent}/");
    }
    parent.to_owned()
}

/// `getAncestorPaths`: every directory between `root` (exclusive) and the
/// file (exclusive). Empty when the file is outside the root.
pub fn ancestor_paths(file_path: &str, root: &str) -> Vec<String> {
    let root = normalize_path(root);
    let file = normalize_path(file_path);
    if !is_path_within_root(&file, &root) {
        return Vec::new();
    }
    let relative = file[root.len()..].trim_start_matches('/');
    let parts: Vec<&str> = relative.split('/').collect();
    let mut ancestors = Vec::new();
    let mut current = root;
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        current = if current.ends_with('/') {
            format!("{current}{part}")
        } else if current.is_empty() {
            (*part).to_owned()
        } else {
            format!("{current}/{part}")
        };
        ancestors.push(current.clone());
    }
    ancestors
}

/// `getDisplayPath`: path relative to the root when inside it, else the
/// normalized path. `root` is used as given (like React), so pass the
/// normalized workspace root.
pub fn display_path(root: Option<&str>, path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let normalized = normalize_path(path);
    let Some(root) = root.filter(|r| is_path_within_root(&normalized, r)) else {
        return normalized;
    };
    let relative = normalized.get(root.len()..).unwrap_or("");
    relative.strip_prefix('/').unwrap_or(relative).to_owned()
}

/// `toRootRelativePath`: workspace-relative for paths under `root`, every
/// other path unchanged (so lookups keyed by relative path miss).
pub fn to_root_relative_path(path: &str, root: &str) -> String {
    if path == root {
        return path.to_owned();
    }
    let prefix = if root.ends_with('/') {
        root.to_owned()
    } else {
        format!("{root}/")
    };
    path.strip_prefix(&prefix).unwrap_or(path).to_owned()
}

/// Child path of `dir` for an entry named `name`: a root (`/`, `C:/`)
/// already ends in a slash and must not get a second one (it would read as
/// a UNC prefix).
pub fn join_child_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        normalize_path(&format!("{dir}{name}"))
    } else {
        normalize_path(&format!("{dir}/{name}"))
    }
}

/// `path.split('/').pop()`-style last segment.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `isAlwaysHiddenEntryName`: git's own directory, never shown.
pub fn is_always_hidden_entry_name(name: &str) -> bool {
    name == ".git"
}

/// `isAlwaysHiddenPath`: any `.git` segment.
pub fn is_always_hidden_path(path: &str) -> bool {
    normalize_path(path).split('/').any(|s| s == ".git")
}

/// `shouldIgnoreEntryName`: default ignored directory names.
pub fn should_ignore_entry_name(name: &str) -> bool {
    name == "node_modules"
}

/// `shouldIgnorePath`: inside or equal to a `node_modules` directory.
pub fn should_ignore_path(path: &str) -> bool {
    let normalized = normalize_path(path);
    normalized == "node_modules"
        || normalized.ends_with("/node_modules")
        || normalized.contains("/node_modules/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_react() {
        assert_eq!(normalize_path(""), "");
        assert_eq!(normalize_path("a\\b\\c"), "a/b/c");
        assert_eq!(normalize_path("/a//b///c/"), "/a/b/c");
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(normalize_path("//"), "");
        assert_eq!(normalize_path("\\\\srv\\share\\"), "//srv/share");
        assert_eq!(normalize_path("C:\\"), "C:/");
        assert_eq!(normalize_path("C:/repo/"), "C:/repo");
    }

    #[test]
    fn absolute_and_comparable() {
        assert!(is_absolute_path("/a"));
        assert!(is_absolute_path("C:/a"));
        assert!(!is_absolute_path("a/b"));
        assert_eq!(to_comparable_path("C:/Repo"), "c:/repo");
        assert_eq!(to_comparable_path("/Repo"), "/Repo");
    }

    #[test]
    fn treats_every_absolute_path_as_inside_slash() {
        assert!(is_path_within_root("/bin", "/"));
        assert!(is_path_within_root("/", "/"));
        assert!(is_path_within_root("/bin/bash", "/"));
        assert!(!is_path_within_root("relative/path", "/"));
        assert!(!is_path_within_root("", "/"));
    }

    #[test]
    fn treats_drive_children_as_inside_a_windows_drive_root() {
        assert!(is_path_within_root("C:/Windows", "C:/"));
        assert!(is_path_within_root("c:/windows", "C:/"));
        assert!(is_path_within_root("C:/", "C:/"));
        assert!(!is_path_within_root("D:/other", "C:/"));
    }

    #[test]
    fn rejects_sibling_prefixes_for_normal_roots() {
        assert!(is_path_within_root("/repo", "/repo"));
        assert!(is_path_within_root("/repo/a.ts", "/repo"));
        assert!(!is_path_within_root("/repo2/x.ts", "/repo"));
        assert!(!is_path_within_root("/other/file.ts", "/repo"));
    }

    #[test]
    fn builds_ancestors_without_doubling_the_root_slash() {
        assert_eq!(ancestor_paths("/a/b", "/"), vec!["/a"]);
        assert!(ancestor_paths("/a", "/").is_empty());
        assert_eq!(ancestor_paths("C:/a/b", "C:/"), vec!["C:/a"]);
        assert_eq!(ancestor_paths("/repo/a/b", "/repo"), vec!["/repo/a"]);
        assert_eq!(
            ancestor_paths("/repo/a/b/c.ts", "/repo"),
            vec!["/repo/a", "/repo/a/b"]
        );
        assert!(ancestor_paths("/other/a", "/repo").is_empty());
    }

    #[test]
    fn displays_root_children_as_relative_paths() {
        assert_eq!(display_path(Some("/"), "/bin"), "bin");
        assert_eq!(display_path(Some("/"), "/bin/bash"), "bin/bash");
        assert_eq!(display_path(Some("C:/"), "C:/Windows"), "Windows");
        assert_eq!(display_path(Some("/repo"), "/repo/a/b.ts"), "a/b.ts");
        assert_eq!(
            display_path(Some("/repo"), "/other/file.ts"),
            "/other/file.ts"
        );
        assert_eq!(display_path(None, "/x/y/"), "/x/y");
        assert_eq!(display_path(Some("/repo"), ""), "");
    }

    #[test]
    fn parent_directories() {
        assert_eq!(parent_directory_path("/a/b/c.ts"), "/a/b");
        assert_eq!(parent_directory_path("/a"), "/");
        assert_eq!(parent_directory_path("/"), "/");
        assert_eq!(parent_directory_path("C:/a"), "C:/");
        assert_eq!(parent_directory_path("C:/"), "C:/");
        assert_eq!(parent_directory_path("name"), "name");
        assert_eq!(parent_directory_path(""), "");
    }

    #[test]
    fn root_relative_paths_pass_outsiders_through() {
        let root = "/repo";
        assert_eq!(to_root_relative_path("/repo/a.ts", root), "a.ts");
        assert_eq!(to_root_relative_path("/repo/a/b.ts", root), "a/b.ts");
        assert_eq!(
            to_root_relative_path("/other/file.ts", root),
            "/other/file.ts"
        );
        assert_eq!(to_root_relative_path(root, root), root);
        assert_eq!(to_root_relative_path("/repo2/x.ts", root), "/repo2/x.ts");
        assert_eq!(to_root_relative_path("/a.ts", "/"), "a.ts");
        assert_eq!(to_root_relative_path("/", "/"), "/");
        assert_eq!(to_root_relative_path("C:/a/b.ts", "C:/"), "a/b.ts");
        assert_eq!(to_root_relative_path("C:/", "C:/"), "C:/");
    }

    #[test]
    fn child_paths_of_roots_do_not_double_the_slash() {
        assert_eq!(join_child_path("/", "bin"), "/bin");
        assert_eq!(join_child_path("C:/", "Windows"), "C:/Windows");
        assert_eq!(join_child_path("/repo", "src"), "/repo/src");
    }

    #[test]
    fn hidden_and_ignored() {
        assert!(is_always_hidden_entry_name(".git"));
        assert!(!is_always_hidden_entry_name(".github"));
        assert!(is_always_hidden_path("/repo/.git/config"));
        assert!(is_always_hidden_path(".git"));
        assert!(!is_always_hidden_path("/repo/.github/x"));
        assert!(should_ignore_entry_name("node_modules"));
        assert!(should_ignore_path("node_modules"));
        assert!(should_ignore_path("/repo/node_modules"));
        assert!(should_ignore_path("/repo/node_modules/x/y.js"));
        assert!(!should_ignore_path("/repo/my_node_modules/x"));
    }
}
