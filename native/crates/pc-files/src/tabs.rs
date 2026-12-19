//! Open files, selection and expanded folders per workspace root, ported
//! from `stores/useFilesViewTabsStore.ts` (actions, caps, Windows-aware
//! comparison and its tests), the close behaviour of
//! `FilesView.handleCloseFile` (`getNextOpenFile`) and the unsaved-changes
//! intent of `useDirtyFileNavigation.ts`.
//!
//! React has no preview tab: every opened file is a regular tab, appended
//! in open order, and there is no pinning. Selecting a path that is not
//! open opens it at the end.
//!
//! State is plain data (`Serialize`/`Deserialize`) so the app can persist
//! it; [`FilesTabs::sanitize`] applies the same caps and root checks as the
//! store's persistence (without its 90-day expiry, which needs a wall
//! clock the model does not own).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::path::{is_path_within_root, normalize_path, to_comparable_path};

/// Most open files kept per root.
pub const MAX_OPEN_PATHS_PER_ROOT: usize = 50;
/// Most expanded folders kept per root.
pub const MAX_EXPANDED_PATHS_PER_ROOT: usize = 500;
/// Longer paths are dropped when sanitizing.
pub const MAX_PATH_LENGTH: usize = 4096;
/// Most roots kept; the least recently touched are dropped.
pub const MAX_ROOTS: usize = 20;

/// `RootTabsState`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootTabs {
    /// Tab order.
    pub open_paths: Vec<String>,
    pub selected_path: Option<String>,
    pub expanded_paths: Vec<String>,
    /// Recency counter for the [`MAX_ROOTS`] cap (bigger is newer).
    #[serde(default)]
    pub touched: u64,
}

/// Tab and expansion state for every root of one runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesTabs {
    by_root: BTreeMap<String, RootTabs>,
    #[serde(default)]
    clock: u64,
}

fn same(a: &str, b: &str) -> bool {
    to_comparable_path(a) == to_comparable_path(b)
}

/// `path` is `prefix` or below it (segment boundary), case-insensitively
/// for drive paths.
fn within_prefix(candidate: &str, prefix: &str) -> bool {
    let candidate = to_comparable_path(candidate);
    let prefix = to_comparable_path(prefix);
    let with_slash = if prefix.ends_with('/') {
        prefix.clone()
    } else {
        format!("{prefix}/")
    };
    candidate == prefix || candidate.starts_with(&with_slash)
}

fn dedup_keep_first(paths: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

impl FilesTabs {
    /// The state of a root (normalized), if any.
    pub fn root(&self, root: &str) -> Option<&RootTabs> {
        self.by_root.get(&normalize_path(root.trim()))
    }

    pub fn open_paths(&self, root: &str) -> &[String] {
        self.root(root).map_or(&[], |r| r.open_paths.as_slice())
    }

    pub fn expanded_paths(&self, root: &str) -> &[String] {
        self.root(root).map_or(&[], |r| r.expanded_paths.as_slice())
    }

    /// The selected path, falling back to the first open one the way
    /// `FilesView` reads `selectedPath ?? openPaths[0]`.
    pub fn selected_path(&self, root: &str) -> Option<&str> {
        let state = self.root(root)?;
        state
            .selected_path
            .as_deref()
            .or_else(|| state.open_paths.first().map(String::as_str))
    }

    pub fn expanded_set(&self, root: &str) -> std::collections::HashSet<String> {
        self.expanded_paths(root).iter().cloned().collect()
    }

    fn entry(&mut self, root: &str) -> &mut RootTabs {
        self.clock += 1;
        let touched = self.clock;
        let state = self.by_root.entry(root.to_owned()).or_default();
        state.touched = touched;
        state
    }

    fn clamp_roots(&mut self) {
        while self.by_root.len() > MAX_ROOTS {
            let oldest = self
                .by_root
                .iter()
                .min_by_key(|(_, s)| s.touched)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(key) => self.by_root.remove(&key),
                None => break,
            };
        }
    }

    fn clean(root: &str, path: &str) -> Option<(String, String)> {
        let root = normalize_path(root.trim());
        let path = normalize_path(path.trim());
        (!root.is_empty() && !path.is_empty()).then_some((root, path))
    }

    /// `addOpenPath`: append when not open; selects it only when nothing is
    /// selected. Paths outside the root are ignored unless
    /// `allow_outside_root`.
    pub fn add_open_path(&mut self, root: &str, path: &str, allow_outside_root: bool) {
        let Some((root, path)) = Self::clean(root, path) else {
            return;
        };
        if !allow_outside_root && !is_path_within_root(&path, &root) {
            return;
        }
        let state = self.entry(&root);
        if !state.open_paths.contains(&path) {
            state.open_paths.push(path.clone());
        }
        if state.selected_path.is_none() {
            state.selected_path = Some(path);
        }
        self.clamp_roots();
    }

    /// `removeOpenPath`: closes one tab. If it was selected, selection falls
    /// to the first remaining tab; [`close_tab`](Self::close_tab) is the
    /// full user close that picks the neighbour.
    pub fn remove_open_path(&mut self, root: &str, path: &str) {
        let Some((root, path)) = Self::clean(root, path) else {
            return;
        };
        let Some(current) = self.by_root.get(&root) else {
            return;
        };
        let selected_matches = current
            .selected_path
            .as_deref()
            .is_some_and(|s| same(s, &path));
        if !current.open_paths.iter().any(|p| same(p, &path)) && !selected_matches {
            return;
        }
        let state = self.entry(&root);
        state.open_paths.retain(|p| !same(p, &path));
        if selected_matches {
            state.selected_path = state.open_paths.first().cloned();
        }
    }

    /// `removeOpenPathsByPrefix`: a deleted or renamed folder closes every
    /// tab under it.
    pub fn remove_open_paths_by_prefix(&mut self, root: &str, prefix: &str) {
        let Some((root, prefix)) = Self::clean(root, prefix) else {
            return;
        };
        let Some(current) = self.by_root.get(&root) else {
            return;
        };
        if !current.open_paths.iter().any(|p| within_prefix(p, &prefix)) {
            return;
        }
        let state = self.entry(&root);
        state.open_paths.retain(|p| !within_prefix(p, &prefix));
        if state
            .selected_path
            .as_deref()
            .is_some_and(|s| within_prefix(s, &prefix))
        {
            state.selected_path = state.open_paths.first().cloned();
        }
    }

    /// `removeExpandedPathsByPrefix`.
    pub fn remove_expanded_paths_by_prefix(&mut self, root: &str, prefix: &str) {
        let Some((root, prefix)) = Self::clean(root, prefix) else {
            return;
        };
        let Some(current) = self.by_root.get(&root) else {
            return;
        };
        if !current
            .expanded_paths
            .iter()
            .any(|p| within_prefix(p, &prefix))
        {
            return;
        }
        let state = self.entry(&root);
        state.expanded_paths.retain(|p| !within_prefix(p, &prefix));
    }

    /// `setSelectedPath`: selects (opening the tab when it is not open), or
    /// clears with `None`.
    pub fn set_selected_path(&mut self, root: &str, path: Option<&str>, allow_outside_root: bool) {
        let root = normalize_path(root.trim());
        if root.is_empty() {
            return;
        }
        let path = path
            .map(|p| normalize_path(p.trim()))
            .filter(|p| !p.is_empty());
        if let Some(p) = &path
            && !allow_outside_root
            && !is_path_within_root(p, &root)
        {
            return;
        }
        let state = self.entry(&root);
        if let Some(p) = &path
            && !state.open_paths.contains(p)
        {
            state.open_paths.push(p.clone());
        }
        state.selected_path = path;
        self.clamp_roots();
    }

    /// `ensureSelectedPath`: with nothing selected, select the first tab.
    pub fn ensure_selected_path(&mut self, root: &str) {
        let root = normalize_path(root.trim());
        let Some(current) = self.by_root.get(&root) else {
            return;
        };
        if current.selected_path.is_some() {
            return;
        }
        if let Some(first) = current.open_paths.first().cloned() {
            self.set_selected_path(&root, Some(&first), false);
        }
    }

    /// The user closing a tab (`handleCloseFile` after any unsaved-changes
    /// prompt): the tab is removed and, when it was the selected one, the
    /// next tab to its right (else the previous one) becomes selected;
    /// with no other tab the selection clears. Closing an inactive tab
    /// leaves the selection alone. Returns the newly selected path, if the
    /// selection moved to one (the caller loads it).
    pub fn close_tab(&mut self, root: &str, path: &str) -> CloseOutcome {
        let normalized_root = normalize_path(root.trim());
        let path = normalize_path(path.trim());
        let was_selected = self
            .selected_path(&normalized_root)
            .is_some_and(|s| same(s, &path));
        let next = next_open_path(self.open_paths(&normalized_root), &path);
        self.remove_open_path(&normalized_root, &path);
        if !was_selected {
            return CloseOutcome::SelectionUnchanged;
        }
        match next {
            Some(next) => {
                self.set_selected_path(&normalized_root, Some(&next), true);
                CloseOutcome::Selected(next)
            }
            None => {
                self.set_selected_path(&normalized_root, None, true);
                CloseOutcome::Cleared
            }
        }
    }

    /// `toggleExpandedPath` (the path must be inside the root).
    pub fn toggle_expanded(&mut self, root: &str, path: &str) {
        let Some((root, path)) = Self::clean(root, path) else {
            return;
        };
        if !is_path_within_root(&path, &root) {
            return;
        }
        let state = self.entry(&root);
        if let Some(i) = state.expanded_paths.iter().position(|p| *p == path) {
            state.expanded_paths.remove(i);
        } else {
            state.expanded_paths.push(path);
        }
        self.clamp_roots();
    }

    /// `expandPath`.
    pub fn expand(&mut self, root: &str, path: &str) {
        self.expand_all(root, &[path.to_owned()]);
    }

    /// `expandPaths`: adds the missing ones (inside the root), in order.
    pub fn expand_all(&mut self, root: &str, paths: &[String]) {
        let root = normalize_path(root.trim());
        if root.is_empty() {
            return;
        }
        let wanted: Vec<String> = paths
            .iter()
            .map(|p| normalize_path(p.trim()))
            .filter(|p| !p.is_empty() && is_path_within_root(p, &root))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let existing = self.expanded_paths(&root).to_vec();
        let fresh: Vec<String> = dedup_keep_first(
            wanted
                .into_iter()
                .filter(|p| !existing.contains(p))
                .collect(),
        );
        if fresh.is_empty() {
            return;
        }
        let state = self.entry(&root);
        state.expanded_paths.extend(fresh);
        self.clamp_roots();
    }

    /// `collapseAllExpandedPaths`.
    pub fn collapse_all(&mut self, root: &str) {
        let root = normalize_path(root.trim());
        if self.expanded_paths(&root).is_empty() {
            return;
        }
        self.entry(&root).expanded_paths.clear();
    }

    /// Persistence rules (`sanitizeByRoot`): normalized roots and paths,
    /// paths inside their root and within [`MAX_PATH_LENGTH`], duplicates
    /// dropped, the newest [`MAX_OPEN_PATHS_PER_ROOT`] and
    /// [`MAX_EXPANDED_PATHS_PER_ROOT`] kept, a selection outside the root
    /// replaced by the first tab, [`MAX_ROOTS`] enforced.
    pub fn sanitize(self) -> Self {
        let mut out = Self {
            by_root: BTreeMap::new(),
            clock: self.clock,
        };
        for (raw_root, state) in self.by_root {
            let root = normalize_path(&raw_root);
            if root.is_empty() {
                continue;
            }
            let keep = |paths: Vec<String>, cap: usize| {
                let paths: Vec<String> = dedup_keep_first(
                    paths
                        .iter()
                        .map(|p| normalize_path(p))
                        .filter(|p| p.len() <= MAX_PATH_LENGTH && is_path_within_root(p, &root))
                        .collect(),
                );
                let skip = paths.len().saturating_sub(cap);
                paths.into_iter().skip(skip).collect::<Vec<_>>()
            };
            let open_paths = keep(state.open_paths, MAX_OPEN_PATHS_PER_ROOT);
            let expanded_paths = keep(state.expanded_paths, MAX_EXPANDED_PATHS_PER_ROOT);
            let selected_path = state
                .selected_path
                .map(|p| normalize_path(&p))
                .filter(|p| is_path_within_root(p, &root))
                .or_else(|| open_paths.first().cloned());
            let merged = out.by_root.entry(root).or_default();
            if merged.open_paths.is_empty() && merged.expanded_paths.is_empty() {
                *merged = RootTabs {
                    open_paths,
                    selected_path,
                    expanded_paths,
                    touched: state.touched,
                };
            } else {
                merged.open_paths =
                    dedup_keep_first([merged.open_paths.clone(), open_paths].concat());
                merged.expanded_paths =
                    dedup_keep_first([merged.expanded_paths.clone(), expanded_paths].concat());
                merged.selected_path = merged.selected_path.clone().or(selected_path);
                merged.touched = merged.touched.max(state.touched);
            }
        }
        out.clamp_roots();
        out
    }
}

/// What [`FilesTabs::close_tab`] did to the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseOutcome {
    /// An inactive tab closed; nothing to load.
    SelectionUnchanged,
    /// The neighbour is now selected; load it.
    Selected(String),
    /// No tab is left; show the empty state.
    Cleared,
}

/// `getNextOpenFile`: the tab after `path`, else the one before it; `None`
/// when `path` is not open or is the only tab.
pub fn next_open_path(open_paths: &[String], path: &str) -> Option<String> {
    let index = open_paths.iter().position(|p| p == path)?;
    if open_paths.len() <= 1 {
        return None;
    }
    open_paths
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| open_paths.get(i)))
        .cloned()
}

// ------------------------------------------------------- unsaved changes

/// What the user was doing when the unsaved-changes prompt appeared
/// (`DirtyFileNavigationIntent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavIntent {
    /// Open this file.
    Select(String),
    /// Close this tab, then select `next`.
    Close { path: String, next: Option<String> },
    /// Leave the Files view for another main tab.
    LeaveView(String),
}

/// The single pending intent behind the unsaved-changes prompt
/// (`useDirtyFileNavigation`). The prompt has no cancel: the user saves or
/// discards.
#[derive(Debug, Default)]
pub struct DirtyGuard {
    pending: Option<NavIntent>,
    skip_once: bool,
}

impl DirtyGuard {
    /// Ask to navigate. `true` means blocked: show the prompt and wait for
    /// [`discard`](Self::discard) or [`save_result`](Self::save_result).
    /// `false` means go ahead.
    pub fn request(&mut self, intent: NavIntent, is_dirty: bool) -> bool {
        if self.skip_once {
            self.skip_once = false;
            return false;
        }
        if !is_dirty {
            return false;
        }
        self.pending = Some(intent);
        true
    }

    pub fn prompt_open(&self) -> bool {
        self.pending.is_some()
    }

    fn take(&mut self) -> Option<NavIntent> {
        self.skip_once = true;
        self.pending.take()
    }

    /// Discard the draft and continue with the pending intent. The caller
    /// must revert the draft to the loaded content first.
    pub fn discard(&mut self) -> Option<NavIntent> {
        self.take()
    }

    /// After the save the prompt asked for: on success continue with the
    /// pending intent; on failure the prompt stays open and nothing
    /// continues.
    pub fn save_result(&mut self, saved: bool) -> Option<NavIntent> {
        if !saved {
            self.skip_once = false;
            return None;
        }
        self.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/repo";

    fn tabs_with(paths: &[&str]) -> FilesTabs {
        let mut tabs = FilesTabs::default();
        for p in paths {
            tabs.add_open_path(ROOT, p, false);
        }
        tabs
    }

    #[test]
    fn add_open_appends_and_selects_only_when_nothing_is_selected() {
        let mut tabs = tabs_with(&["/repo/a.ts", "/repo/b.ts", "/repo/a.ts"]);
        assert_eq!(tabs.open_paths(ROOT), ["/repo/a.ts", "/repo/b.ts"]);
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/a.ts"));
        tabs.add_open_path(ROOT, "/elsewhere/x.ts", false);
        assert_eq!(tabs.open_paths(ROOT).len(), 2);
        tabs.add_open_path(ROOT, "/elsewhere/x.ts", true);
        assert_eq!(tabs.open_paths(ROOT).len(), 3);
    }

    #[test]
    fn set_selected_opens_the_tab_and_can_clear() {
        let mut tabs = tabs_with(&["/repo/a.ts"]);
        tabs.set_selected_path(ROOT, Some("/repo/c.ts"), false);
        assert_eq!(tabs.open_paths(ROOT), ["/repo/a.ts", "/repo/c.ts"]);
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/c.ts"));
        tabs.set_selected_path(ROOT, None, false);
        assert_eq!(tabs.root(ROOT).unwrap().selected_path, None);
        // The view falls back to the first tab, and ensure_selected_path sticks to it.
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/a.ts"));
        tabs.ensure_selected_path(ROOT);
        assert_eq!(
            tabs.root(ROOT).unwrap().selected_path.as_deref(),
            Some("/repo/a.ts")
        );
        tabs.set_selected_path(ROOT, Some("/outside/x"), false);
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/a.ts"));
    }

    #[test]
    fn closing_the_selected_tab_selects_the_next_then_the_previous() {
        let mut tabs = tabs_with(&["/repo/a", "/repo/b", "/repo/c"]);
        tabs.set_selected_path(ROOT, Some("/repo/b"), false);
        assert_eq!(
            tabs.close_tab(ROOT, "/repo/b"),
            CloseOutcome::Selected("/repo/c".into())
        );
        assert_eq!(tabs.open_paths(ROOT), ["/repo/a", "/repo/c"]);
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/c"));
        assert_eq!(
            tabs.close_tab(ROOT, "/repo/c"),
            CloseOutcome::Selected("/repo/a".into())
        );
        assert_eq!(tabs.close_tab(ROOT, "/repo/a"), CloseOutcome::Cleared);
        assert!(tabs.open_paths(ROOT).is_empty());
        assert_eq!(tabs.selected_path(ROOT), None);
    }

    #[test]
    fn closing_an_inactive_tab_keeps_the_selection() {
        let mut tabs = tabs_with(&["/repo/a", "/repo/b", "/repo/c"]);
        tabs.set_selected_path(ROOT, Some("/repo/c"), false);
        assert_eq!(
            tabs.close_tab(ROOT, "/repo/a"),
            CloseOutcome::SelectionUnchanged
        );
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/c"));
        assert_eq!(tabs.open_paths(ROOT), ["/repo/b", "/repo/c"]);
    }

    #[test]
    fn next_open_path_rules() {
        let open: Vec<String> = ["a", "b", "c"].iter().map(|s| (*s).into()).collect();
        assert_eq!(next_open_path(&open, "a").as_deref(), Some("b"));
        assert_eq!(next_open_path(&open, "c").as_deref(), Some("b"));
        assert_eq!(next_open_path(&open, "zzz"), None);
        assert_eq!(next_open_path(&["a".to_string()], "a"), None);
    }

    #[test]
    fn remove_open_path_falls_back_to_the_first_tab() {
        let mut tabs = tabs_with(&["/repo/a", "/repo/b", "/repo/c"]);
        tabs.set_selected_path(ROOT, Some("/repo/c"), false);
        tabs.remove_open_path(ROOT, "/repo/c");
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/a"));
        tabs.remove_open_path(ROOT, "/repo/missing");
        assert_eq!(tabs.open_paths(ROOT).len(), 2);
    }

    #[test]
    fn removes_open_paths_by_prefix_on_segment_boundaries() {
        let mut tabs = tabs_with(&["/repo/src/a.ts", "/repo/src2/b.ts", "/repo/src"]);
        tabs.set_selected_path(ROOT, Some("/repo/src/a.ts"), false);
        tabs.remove_open_paths_by_prefix(ROOT, "/repo/src");
        assert_eq!(tabs.open_paths(ROOT), ["/repo/src2/b.ts"]);
        assert_eq!(tabs.selected_path(ROOT), Some("/repo/src2/b.ts"));
    }

    #[test]
    fn windows_paths_compare_case_insensitively() {
        let root = "C:/Repo";
        let mut tabs = FilesTabs::default();
        tabs.add_open_path(root, "C:/Repo/src/a.ts", false);
        tabs.add_open_path(root, "C:/Repo/other.ts", false);
        tabs.set_selected_path(root, Some("C:/Repo/src/a.ts"), false);
        tabs.remove_open_paths_by_prefix(root, "c:/repo/src");
        assert_eq!(tabs.open_paths(root), ["C:/Repo/other.ts"]);
        assert_eq!(tabs.selected_path(root), Some("C:/Repo/other.ts"));

        let mut tabs = FilesTabs::default();
        tabs.add_open_path(root, "C:/Repo/src/a.ts", false);
        tabs.add_open_path(root, "C:/Repo/other.ts", false);
        tabs.set_selected_path(root, Some("C:/Repo/src/a.ts"), false);
        tabs.remove_open_path(root, "c:/repo/src/a.ts");
        assert_eq!(tabs.open_paths(root), ["C:/Repo/other.ts"]);
        assert_eq!(tabs.selected_path(root), Some("C:/Repo/other.ts"));
    }

    #[test]
    fn expansion_actions() {
        let mut tabs = FilesTabs::default();
        tabs.toggle_expanded(ROOT, "/repo/src");
        tabs.toggle_expanded(ROOT, "/outside");
        assert_eq!(tabs.expanded_paths(ROOT), ["/repo/src"]);
        tabs.expand_all(
            ROOT,
            &[
                "/repo/src".into(),
                "/repo/a".into(),
                "/repo/a".into(),
                "/x".into(),
            ],
        );
        assert_eq!(tabs.expanded_paths(ROOT), ["/repo/src", "/repo/a"]);
        tabs.toggle_expanded(ROOT, "/repo/src");
        assert_eq!(tabs.expanded_paths(ROOT), ["/repo/a"]);
        tabs.expand(ROOT, "/repo/a/b");
        tabs.remove_expanded_paths_by_prefix(ROOT, "/repo/a");
        assert!(tabs.expanded_paths(ROOT).is_empty());
        tabs.expand(ROOT, "/repo/z");
        tabs.collapse_all(ROOT);
        assert!(tabs.expanded_paths(ROOT).is_empty());
        assert!(tabs.expanded_set(ROOT).is_empty());
    }

    #[test]
    fn sanitize_applies_caps_and_root_checks() {
        let mut tabs = FilesTabs::default();
        for i in 0..60 {
            tabs.add_open_path(ROOT, &format!("/repo/f{i}"), false);
        }
        tabs.add_open_path(
            ROOT,
            &format!("/repo/{}", "x".repeat(MAX_PATH_LENGTH)),
            false,
        );
        tabs.set_selected_path(ROOT, Some("/outside"), true);
        let clean = tabs.sanitize();
        let open = clean.open_paths(ROOT);
        assert_eq!(open.len(), MAX_OPEN_PATHS_PER_ROOT);
        assert!(
            open.iter()
                .all(|p| p.len() <= MAX_PATH_LENGTH && p.starts_with("/repo/"))
        );
        assert_eq!(open.last().map(String::as_str), Some("/repo/f59"));
        assert_eq!(clean.selected_path(ROOT), Some("/repo/f10"));
    }

    #[test]
    fn roots_are_capped_by_recency() {
        let mut tabs = FilesTabs::default();
        for i in 0..(MAX_ROOTS + 3) {
            tabs.add_open_path(&format!("/r{i}"), &format!("/r{i}/a"), false);
        }
        assert!(tabs.root("/r0").is_none());
        assert!(tabs.root(&format!("/r{}", MAX_ROOTS + 2)).is_some());
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut tabs = tabs_with(&["/repo/a.ts"]);
        tabs.expand(ROOT, "/repo/src");
        let json = serde_json::to_string(&tabs).unwrap();
        assert!(json.contains("\"openPaths\""));
        let back: FilesTabs = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tabs);
    }

    #[test]
    fn dirty_guard_blocks_until_saved_or_discarded() {
        let mut guard = DirtyGuard::default();
        assert!(!guard.request(NavIntent::Select("/a".into()), false));
        assert!(guard.request(NavIntent::Select("/b".into()), true));
        assert!(guard.prompt_open());
        // A failed save keeps the prompt and the intent.
        assert_eq!(guard.save_result(false), None);
        assert!(guard.prompt_open());
        // A successful save continues, and the continuation's own request passes once.
        assert_eq!(
            guard.save_result(true),
            Some(NavIntent::Select("/b".into()))
        );
        assert!(!guard.prompt_open());
        assert!(!guard.request(NavIntent::Select("/b".into()), true));
        assert!(guard.request(NavIntent::Select("/c".into()), true));
        assert_eq!(guard.discard(), Some(NavIntent::Select("/c".into())));
    }
}
