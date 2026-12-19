//! The lazy directory tree: node mapping and sorting, load tickets that
//! reject stale answers, the failure-is-not-empty directory state,
//! flattening to rows for a virtual list, keyboard navigation and
//! reveal-path planning.
//!
//! Ported from `useFilesTree.ts` (mapping, ticketed loads, polling policy),
//! `filesViewModel.ts` (`sortNodes`), `FilesTreePanel.tsx` (row structure)
//! and `FilesView.tsx` (`ensurePathVisible`), with the unit tests of
//! `useFilesTree.test.ts` that apply without React. React's tree has no
//! keyboard navigation; [`navigate`] is the standard tree semantics added
//! for the native client.
//!
//! The model does no I/O. The caller runs `fs_list` on a worker and hands
//! the answer to [`FilesTree::finish_load`] with the [`LoadTicket`] taken
//! when the request started.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::collate::locale_cmp;
use crate::model::{FsEntry, FsErrorKind};
use crate::path::{
    ancestor_paths, is_absolute_path, is_always_hidden_entry_name, join_child_path, normalize_path,
    should_ignore_entry_name,
};

/// Expanded directories refresh this often while the panel is visible.
pub const POLL_INTERVAL: Duration = Duration::from_secs(8);

/// `FileNode.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
}

/// `FileNode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNode {
    pub name: String,
    /// Absolute, normalized.
    pub path: String,
    pub kind: NodeKind,
    /// Lowercased text after the last `.`, for files whose name has a dot.
    pub extension: Option<String>,
    /// Set for search hits.
    pub relative_path: Option<String>,
    pub size: Option<u64>,
}

impl FileNode {
    pub fn is_directory(&self) -> bool {
        self.kind == NodeKind::Directory
    }

    /// A file node for a bare path (`toFileNode`).
    pub fn file_at(path: &str) -> Self {
        let path = normalize_path(path);
        let name = crate::path::file_name(&path).to_owned();
        Self {
            extension: file_extension_of(&name),
            name,
            path,
            kind: NodeKind::File,
            relative_path: None,
            size: None,
        }
    }
}

fn file_extension_of(name: &str) -> Option<String> {
    name.contains('.')
        .then(|| name.rsplit('.').next().unwrap_or("").to_lowercase())
}

/// `sortNodes`: directories first, then names by locale order.
pub fn sort_nodes(mut nodes: Vec<FileNode>) -> Vec<FileNode> {
    nodes.sort_by(|a, b| {
        if a.kind != b.kind {
            return if a.kind == NodeKind::Directory {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        locale_cmp(&a.name, &b.name)
    });
    nodes
}

/// Which Files surface the tree feeds (`chrome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chrome {
    Desktop,
    Mobile,
}

/// `FilesView` `mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesMode {
    Full,
    EditorOnly,
}

/// `shouldEnableFilesTree`: mobile always needs its directory browser;
/// desktop only in full mode (its editor-only tree column is separate).
pub fn should_enable_files_tree(chrome: Chrome, mode: FilesMode) -> bool {
    chrome == Chrome::Mobile || mode == FilesMode::Full
}

/// What invalidates every loaded directory when it changes (`treeKey`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeScope {
    pub runtime_key: String,
    pub root: String,
    pub show_gitignored: bool,
    pub chrome: Chrome,
}

/// `mapEntries`: drop `.git` always and `node_modules` on desktop unless
/// gitignored files are shown, resolve each path, sort.
pub fn map_entries(
    directory: &str,
    entries: &[FsEntry],
    chrome: Chrome,
    show_gitignored: bool,
) -> Vec<FileNode> {
    let mut nodes = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.name.is_empty() || is_always_hidden_entry_name(&entry.name) {
            continue;
        }
        if chrome == Chrome::Desktop && !show_gitignored && should_ignore_entry_name(&entry.name) {
            continue;
        }
        let normalized = normalize_path(&entry.path);
        let path = if normalized.is_empty() {
            join_child_path(directory, &entry.name)
        } else if is_absolute_path(&normalized) {
            normalized
        } else {
            join_child_path(directory, &normalized)
        };
        let kind = if entry.is_directory {
            NodeKind::Directory
        } else {
            NodeKind::File
        };
        nodes.push(FileNode {
            extension: if kind == NodeKind::File {
                file_extension_of(&entry.name)
            } else {
                None
            },
            name: entry.name.clone(),
            path,
            kind,
            relative_path: None,
            size: None,
        });
    }
    sort_nodes(nodes)
}

// ------------------------------------------------------------ load tickets

/// Authority of one directory request. A completion is applied only while
/// its ticket is still the directory's current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadTicket {
    scope_generation: u64,
    id: u64,
    pub directory: String,
}

/// What [`FilesTree::begin_load`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadStart {
    /// Tree disabled, empty path, or already loaded.
    Skip,
    /// A request for this directory is running; await its result instead of
    /// starting another.
    InFlight,
    /// Run `fs_list` and report with the ticket.
    Start(LoadTicket),
}

/// A failed directory request, reduced to what the tree needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadFailure {
    /// 404: the directory no longer exists.
    pub not_found: bool,
    pub message: String,
}

impl LoadFailure {
    pub fn from_error(error: &pc_client::ClientError) -> Self {
        let message = match error {
            pc_client::ClientError::Server {
                message: Some(m), ..
            } => m.clone(),
            other => other.to_string(),
        };
        Self {
            not_found: FsErrorKind::of(error) == FsErrorKind::NotFound,
            message,
        }
    }
}

/// What [`FilesTree::finish_load`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinishOutcome {
    /// Superseded, scope changed or tree reset: nothing was touched.
    Stale,
    /// The directory is loaded; `changed` is false when the new listing
    /// equals the old one (no republish needed).
    Loaded { changed: bool },
    /// A non-root directory is gone. Collapse it and everything under it
    /// (`removeExpandedPathsByPrefix`); no error row is kept.
    DirectoryRemoved { path: String },
    /// The load failed. Prior children (if any) stay in place beside the
    /// error; the directory is not "loaded".
    Failed { message: String },
}

/// The state of one directory, for rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirState<'a> {
    /// Never requested.
    NotLoaded,
    /// A request is running and nothing is known yet.
    Loading,
    /// Authoritative children (possibly truly empty).
    Loaded(&'a [FileNode]),
    /// The last request failed. `stale` is the last good listing, if any.
    Failed {
        message: &'a str,
        stale: &'a [FileNode],
    },
}

/// The tree model. See the module docs.
#[derive(Debug)]
pub struct FilesTree {
    scope: TreeScope,
    scope_generation: u64,
    next_id: u64,
    enabled: bool,
    visible: bool,
    children: HashMap<String, Vec<FileNode>>,
    errors: HashMap<String, String>,
    loaded: HashSet<String>,
    /// Current ticket id per directory with a running request.
    in_flight: HashMap<String, u64>,
}

impl FilesTree {
    pub fn new(scope: TreeScope) -> Self {
        Self {
            scope,
            scope_generation: 0,
            next_id: 0,
            enabled: true,
            visible: true,
            children: HashMap::new(),
            errors: HashMap::new(),
            loaded: HashSet::new(),
            in_flight: HashMap::new(),
        }
    }

    pub fn scope(&self) -> &TreeScope {
        &self.scope
    }

    /// Change runtime, root, filter or chrome. A different scope drops every
    /// listing and invalidates all running requests (their completions come
    /// back [`FinishOutcome::Stale`]). Returns whether anything changed.
    pub fn set_scope(&mut self, scope: TreeScope) -> bool {
        if scope == self.scope {
            return false;
        }
        self.scope = scope;
        self.reset();
        true
    }

    /// `reset`: forget everything and invalidate running requests.
    pub fn reset(&mut self) {
        self.scope_generation += 1;
        self.children.clear();
        self.errors.clear();
        self.loaded.clear();
        self.in_flight.clear();
    }

    /// Whether this instance needs data at all (see
    /// [`should_enable_files_tree`]). A disabled tree issues no requests.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Hidden surfaces keep their rows and issue no polling.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn is_loaded(&self, path: &str) -> bool {
        self.loaded.contains(&normalize_path(path))
    }

    pub fn is_loading(&self, path: &str) -> bool {
        self.in_flight.contains_key(&normalize_path(path))
    }

    fn issue(&mut self, directory: String) -> LoadTicket {
        self.next_id += 1;
        self.in_flight.insert(directory.clone(), self.next_id);
        LoadTicket {
            scope_generation: self.scope_generation,
            id: self.next_id,
            directory,
        }
    }

    /// `loadDirectory`: load once. Skips loaded directories, joins a running
    /// request for the same directory, otherwise issues a ticket.
    pub fn begin_load(&mut self, path: &str) -> LoadStart {
        if !self.enabled {
            return LoadStart::Skip;
        }
        let directory = normalize_path(path.trim());
        if directory.is_empty() || self.loaded.contains(&directory) {
            return LoadStart::Skip;
        }
        if self.in_flight.contains_key(&directory) {
            return LoadStart::InFlight;
        }
        LoadStart::Start(self.issue(directory))
    }

    /// `refreshDirectory`: always requests, superseding a running request for
    /// the directory (its completion becomes stale). An empty path refreshes
    /// the root like [`refresh_root`](Self::refresh_root).
    pub fn begin_refresh(&mut self, path: &str) -> Option<LoadTicket> {
        if !self.enabled {
            return None;
        }
        if path.is_empty() {
            return self.refresh_root();
        }
        let directory = normalize_path(path);
        if directory.is_empty() {
            return None;
        }
        self.loaded.remove(&directory);
        self.in_flight.remove(&directory);
        Some(self.issue(directory))
    }

    /// `refreshRoot`: reset everything, then load the root.
    pub fn refresh_root(&mut self) -> Option<LoadTicket> {
        if !self.enabled || self.scope.root.is_empty() {
            return None;
        }
        self.reset();
        let root = normalize_path(&self.scope.root);
        if root.is_empty() {
            return None;
        }
        Some(self.issue(root))
    }

    /// Report a request's answer. `listing` is the raw entries of a
    /// successful `fs_list`, or the failure.
    pub fn finish_load(
        &mut self,
        ticket: &LoadTicket,
        listing: Result<&[FsEntry], LoadFailure>,
    ) -> FinishOutcome {
        let current = ticket.scope_generation == self.scope_generation
            && self.in_flight.get(&ticket.directory) == Some(&ticket.id);
        if !current {
            return FinishOutcome::Stale;
        }
        self.in_flight.remove(&ticket.directory);
        let directory = &ticket.directory;
        match listing {
            Ok(entries) => {
                self.loaded.insert(directory.clone());
                self.errors.remove(directory);
                let mapped = map_entries(
                    directory,
                    entries,
                    self.scope.chrome,
                    self.scope.show_gitignored,
                );
                let changed = self.children.get(directory) != Some(&mapped);
                if changed {
                    self.children.insert(directory.clone(), mapped);
                }
                FinishOutcome::Loaded { changed }
            }
            Err(failure) => {
                let root = normalize_path(&self.scope.root);
                if failure.not_found && !root.is_empty() && *directory != root {
                    self.errors.remove(directory);
                    FinishOutcome::DirectoryRemoved {
                        path: directory.clone(),
                    }
                } else {
                    self.errors
                        .insert(directory.clone(), failure.message.clone());
                    FinishOutcome::Failed {
                        message: failure.message,
                    }
                }
            }
        }
    }

    /// Expanded directories the 8 s poll should refresh: none while hidden
    /// or disabled, and never a directory that is already loading (its
    /// running request carries fresh data).
    pub fn poll_targets(&self, expanded: &[String]) -> Vec<String> {
        if !self.enabled || !self.visible {
            return Vec::new();
        }
        self.idle_dirs(expanded)
    }

    /// What to request when the surface becomes active again: the root when
    /// nothing is expanded and it is not loaded, otherwise every expanded
    /// directory that is not already loading. Use `begin_load` for the root
    /// and `begin_refresh` for the rest.
    pub fn reactivation_targets(&self, expanded: &[String]) -> Reactivation {
        if !self.enabled || !self.visible {
            return Reactivation::default();
        }
        let root = normalize_path(&self.scope.root);
        if expanded.is_empty() {
            let load_root = !root.is_empty() && !self.loaded.contains(&root);
            return Reactivation {
                load_root,
                refresh: Vec::new(),
            };
        }
        Reactivation {
            load_root: false,
            refresh: self.idle_dirs(expanded),
        }
    }

    fn idle_dirs(&self, expanded: &[String]) -> Vec<String> {
        expanded
            .iter()
            .filter(|p| !self.in_flight.contains_key(&normalize_path(p)))
            .cloned()
            .collect()
    }

    /// The directory's state for rendering.
    pub fn dir_state(&self, path: &str) -> DirState<'_> {
        let directory = normalize_path(path);
        let children = self.children.get(&directory).map(Vec::as_slice);
        if let Some(message) = self.errors.get(&directory) {
            return DirState::Failed {
                message,
                stale: children.unwrap_or(&[]),
            };
        }
        // Children exist only after a successful listing; a refresh in
        // progress keeps showing them until the new answer lands.
        match children {
            Some(nodes) => DirState::Loaded(nodes),
            None if self.in_flight.contains_key(&directory) => DirState::Loading,
            None => DirState::NotLoaded,
        }
    }

    /// Children of a directory (empty when unknown). Check
    /// [`dir_state`](Self::dir_state) to tell empty from unknown or failed.
    pub fn children(&self, path: &str) -> &[FileNode] {
        self.children
            .get(&normalize_path(path))
            .map_or(&[], Vec::as_slice)
    }

    /// The root's load error, for the panel's top-level error state.
    pub fn root_error(&self) -> Option<&str> {
        self.errors
            .get(&normalize_path(&self.scope.root))
            .map(String::as_str)
    }

    /// `hasTree`: the root has children to show.
    pub fn has_tree(&self) -> bool {
        self.children
            .contains_key(&normalize_path(&self.scope.root))
    }

    /// Of `paths`, those not loaded yet (what a reveal must request).
    pub fn unloaded<'a>(&self, paths: &'a [String]) -> Vec<&'a String> {
        paths.iter().filter(|p| !self.is_loaded(p)).collect()
    }

    /// Flatten the tree from the root into visible rows, in display order.
    pub fn rows(&self, expanded: &HashSet<String>) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        let root = normalize_path(&self.scope.root);
        if !root.is_empty() {
            self.push_rows(&root, 0, expanded, &mut rows);
        }
        rows
    }

    fn push_rows(
        &self,
        directory: &str,
        depth: usize,
        expanded: &HashSet<String>,
        rows: &mut Vec<TreeRow>,
    ) {
        for node in self.children(directory) {
            let is_dir = node.is_directory();
            let is_expanded = is_dir && expanded.contains(&node.path);
            rows.push(TreeRow::Node {
                node: node.clone(),
                depth,
                expanded: is_expanded,
                loading: is_expanded
                    && matches!(
                        self.dir_state(&node.path),
                        DirState::Loading | DirState::NotLoaded
                    ),
            });
            if is_expanded {
                if let Some(message) = self.errors.get(&node.path) {
                    rows.push(TreeRow::LoadError {
                        directory: node.path.clone(),
                        message: message.clone(),
                        depth: depth + 1,
                    });
                }
                self.push_rows(&node.path, depth + 1, expanded, rows);
            }
        }
    }
}

/// See [`FilesTree::reactivation_targets`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reactivation {
    pub load_root: bool,
    pub refresh: Vec<String>,
}

/// One visible row of the flattened tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRow {
    Node {
        node: FileNode,
        /// 0 for root children.
        depth: usize,
        /// Directories only.
        expanded: bool,
        /// Expanded directory whose first listing has not arrived.
        loading: bool,
    },
    /// An expanded directory failed to load. Shown with a Refresh action
    /// (`begin_refresh(directory)`) before any stale children.
    LoadError {
        directory: String,
        message: String,
        depth: usize,
    },
}

impl TreeRow {
    /// The node path, for node rows.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Node { node, .. } => Some(&node.path),
            Self::LoadError { .. } => None,
        }
    }

    pub fn depth(&self) -> usize {
        match self {
            Self::Node { depth, .. } | Self::LoadError { depth, .. } => *depth,
        }
    }
}

/// Index of a node row, for scrolling it into view.
pub fn row_index(rows: &[TreeRow], path: &str) -> Option<usize> {
    rows.iter().position(|r| r.path() == Some(path))
}

// ---------------------------------------------------------------- reveal

/// `ensurePathVisible`: the directories to expand so `target` shows
/// (its ancestors under `root`, plus the target itself when
/// `include_target`). Request the ones [`FilesTree::unloaded`] reports.
pub fn reveal_paths(root: &str, target: &str, include_target: bool) -> Vec<String> {
    let mut paths = ancestor_paths(target, root);
    if include_target {
        paths.push(normalize_path(target));
    }
    paths
}

// ------------------------------------------------------------- keyboard

/// Keys the tree handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
}

/// What the caller should do after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavAction {
    None,
    /// Expand the directory (and load it if needed).
    Expand(String),
    Collapse(String),
    /// Open the file in the editor.
    Open(String),
}

/// Result of [`navigate`]: the new cursor path and an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavOutcome {
    pub cursor: Option<String>,
    pub action: NavAction,
}

/// Keyboard semantics of a tree view (WAI-ARIA):
///
/// - Up/Down move the cursor one row (clamped; nothing focused starts at
///   the first row on Down and the last on Up). Error rows are skipped.
/// - Right: a collapsed directory expands; an expanded one moves to its
///   first child; a file does nothing.
/// - Left: an expanded directory collapses; anything else moves to its
///   parent directory row.
/// - Home/End: first/last row.
/// - Enter: opens a file, toggles a directory.
pub fn navigate(rows: &[TreeRow], cursor: Option<&str>, key: NavKey) -> NavOutcome {
    let nodes: Vec<(usize, &FileNode, usize, bool)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match r {
            TreeRow::Node {
                node,
                depth,
                expanded,
                ..
            } => Some((i, node, *depth, *expanded)),
            TreeRow::LoadError { .. } => None,
        })
        .collect();
    let stay = |cursor: Option<&str>| NavOutcome {
        cursor: cursor.map(str::to_owned),
        action: NavAction::None,
    };
    if nodes.is_empty() {
        return stay(None);
    }
    let at = cursor.and_then(|c| nodes.iter().position(|(_, n, _, _)| n.path == c));
    let moved = |index: usize| NavOutcome {
        cursor: Some(nodes[index].1.path.clone()),
        action: NavAction::None,
    };
    let last = nodes.len() - 1;
    match key {
        NavKey::Home => moved(0),
        NavKey::End => moved(last),
        NavKey::Down => moved(at.map_or(0, |i| (i + 1).min(last))),
        NavKey::Up => moved(at.map_or(last, |i| i.saturating_sub(1))),
        NavKey::Right | NavKey::Left | NavKey::Enter => {
            let Some(i) = at else {
                return moved(0);
            };
            let (_, node, depth, expanded) = nodes[i];
            let path = node.path.clone();
            match key {
                NavKey::Right if node.is_directory() && !expanded => NavOutcome {
                    cursor: Some(path.clone()),
                    action: NavAction::Expand(path),
                },
                NavKey::Right if node.is_directory() => {
                    match nodes.get(i + 1).filter(|(_, _, d, _)| *d == depth + 1) {
                        Some(_) => moved(i + 1),
                        None => stay(Some(&path)),
                    }
                }
                NavKey::Right => stay(Some(&path)),
                NavKey::Left if node.is_directory() && expanded => NavOutcome {
                    cursor: Some(path.clone()),
                    action: NavAction::Collapse(path),
                },
                NavKey::Left => {
                    let parent = nodes[..i]
                        .iter()
                        .rposition(|(_, n, d, _)| *d + 1 == depth && n.is_directory());
                    match parent {
                        Some(p) => moved(p),
                        None => stay(Some(&path)),
                    }
                }
                _ if node.is_directory() => NavOutcome {
                    cursor: Some(path.clone()),
                    action: if expanded {
                        NavAction::Collapse(path)
                    } else {
                        NavAction::Expand(path)
                    },
                },
                _ => NavOutcome {
                    cursor: Some(path.clone()),
                    action: NavAction::Open(path),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, dir: &str, is_dir: bool) -> FsEntry {
        FsEntry {
            name: name.into(),
            path: format!("{}/{name}", dir.trim_end_matches('/')),
            is_directory: is_dir,
            is_file: !is_dir,
            is_symbolic_link: false,
        }
    }

    fn scope(root: &str) -> TreeScope {
        TreeScope {
            runtime_key: "rt".into(),
            root: root.into(),
            show_gitignored: false,
            chrome: Chrome::Desktop,
        }
    }

    fn failure(message: &str) -> LoadFailure {
        LoadFailure {
            not_found: false,
            message: message.into(),
        }
    }

    fn start(tree: &mut FilesTree, path: &str) -> LoadTicket {
        match tree.begin_load(path) {
            LoadStart::Start(t) => t,
            other => panic!("expected a ticket, got {other:?}"),
        }
    }

    fn names(nodes: &[FileNode]) -> Vec<&str> {
        nodes.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn sorts_directories_first_then_by_locale() {
        let entries = vec![
            entry("b.ts", "/r", false),
            entry("Zeta", "/r", true),
            entry("a.ts", "/r", false),
            entry("alpha", "/r", true),
            entry("B.ts", "/r", false),
        ];
        let nodes = map_entries("/r", &entries, Chrome::Desktop, false);
        assert_eq!(names(&nodes), vec!["alpha", "Zeta", "a.ts", "b.ts", "B.ts"]);
    }

    #[test]
    fn hides_git_always_and_node_modules_on_desktop_only() {
        let entries = vec![
            entry(".git", "/r", true),
            entry("node_modules", "/r", true),
            entry(".github", "/r", true),
            entry("src", "/r", true),
        ];
        let desktop = map_entries("/r", &entries, Chrome::Desktop, false);
        assert_eq!(names(&desktop), vec![".github", "src"]);
        let shown = map_entries("/r", &entries, Chrome::Desktop, true);
        assert_eq!(names(&shown), vec![".github", "node_modules", "src"]);
        let mobile = map_entries("/r", &entries, Chrome::Mobile, false);
        assert_eq!(names(&mobile), vec![".github", "node_modules", "src"]);
    }

    #[test]
    fn extension_only_for_dotted_files() {
        let nodes = map_entries(
            "/r",
            &[
                entry("A.TS", "/r", false),
                entry("Makefile", "/r", false),
                entry("d.x", "/r", true),
            ],
            Chrome::Desktop,
            false,
        );
        let by = |n: &str| nodes.iter().find(|x| x.name == n).unwrap();
        assert_eq!(by("A.TS").extension.as_deref(), Some("ts"));
        assert_eq!(by("Makefile").extension, None);
        assert_eq!(by("d.x").extension, None);
    }

    #[test]
    fn children_of_slash_join_without_a_double_slash() {
        let mut e = entry("bin", "/", true);
        e.path = "bin".into(); // relative path from the server
        let nodes = map_entries("/", &[e], Chrome::Desktop, false);
        assert_eq!(nodes[0].path, "/bin");
        let mut e = entry("x", "/", false);
        e.path = String::new();
        assert_eq!(
            map_entries("C:/", &[e], Chrome::Desktop, false)[0].path,
            "C:/x"
        );
    }

    #[test]
    fn needs_tree_policy() {
        assert!(should_enable_files_tree(
            Chrome::Mobile,
            FilesMode::EditorOnly
        ));
        assert!(should_enable_files_tree(Chrome::Mobile, FilesMode::Full));
        assert!(should_enable_files_tree(Chrome::Desktop, FilesMode::Full));
        assert!(!should_enable_files_tree(
            Chrome::Desktop,
            FilesMode::EditorOnly
        ));
    }

    #[test]
    fn load_applies_once_and_loaded_dirs_are_skipped() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        assert!(tree.is_loading("/r"));
        assert_eq!(tree.dir_state("/r"), DirState::Loading);
        let entries = [entry("a.ts", "/r", false)];
        assert_eq!(
            tree.finish_load(&t, Ok(&entries)),
            FinishOutcome::Loaded { changed: true }
        );
        assert!(tree.is_loaded("/r"));
        assert_eq!(tree.begin_load("/r"), LoadStart::Skip);
        assert!(matches!(tree.dir_state("/r"), DirState::Loaded(n) if n.len() == 1));
    }

    #[test]
    fn a_successful_empty_listing_is_loaded_and_empty() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r/empty");
        tree.finish_load(&t, Ok(&[]));
        assert_eq!(tree.dir_state("/r/empty"), DirState::Loaded(&[]));
    }

    #[test]
    fn concurrent_same_dir_loads_share_one_request() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        assert_eq!(tree.begin_load("/r"), LoadStart::InFlight);
        assert_eq!(tree.begin_load("/r/"), LoadStart::InFlight);
        tree.finish_load(&t, Ok(&[]));
        assert_eq!(tree.begin_load("/r"), LoadStart::Skip);
    }

    #[test]
    fn unchanged_refresh_reports_no_change() {
        let mut tree = FilesTree::new(scope("/r"));
        let entries = [entry("a.ts", "/r", false)];
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&entries));
        let t = tree.begin_refresh("/r").unwrap();
        assert_eq!(
            tree.finish_load(&t, Ok(&entries)),
            FinishOutcome::Loaded { changed: false }
        );
        let t = tree.begin_refresh("/r").unwrap();
        let more = [entry("a.ts", "/r", false), entry("b.ts", "/r", false)];
        assert_eq!(
            tree.finish_load(&t, Ok(&more)),
            FinishOutcome::Loaded { changed: true }
        );
    }

    #[test]
    fn a_forced_refresh_supersedes_the_running_request() {
        let mut tree = FilesTree::new(scope("/r"));
        let old = start(&mut tree, "/r");
        let new = tree.begin_refresh("/r").unwrap();
        let stale = [entry("old.ts", "/r", false)];
        assert_eq!(tree.finish_load(&old, Ok(&stale)), FinishOutcome::Stale);
        assert!(tree.children("/r").is_empty());
        let fresh = [entry("new.ts", "/r", false)];
        tree.finish_load(&new, Ok(&fresh));
        assert_eq!(names(tree.children("/r")), vec!["new.ts"]);
    }

    #[test]
    fn completions_after_a_scope_change_are_rejected() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        assert!(tree.set_scope(TreeScope {
            runtime_key: "other".into(),
            ..scope("/r")
        }));
        assert_eq!(
            tree.finish_load(&t, Ok(&[entry("a", "/r", false)])),
            FinishOutcome::Stale
        );
        assert!(tree.children("/r").is_empty());
        assert!(!tree.set_scope(TreeScope {
            runtime_key: "other".into(),
            ..scope("/r")
        }));
        // The same directory loads again in the new scope.
        assert!(matches!(tree.begin_load("/r"), LoadStart::Start(_)));
    }

    #[test]
    fn show_gitignored_change_resets_the_tree() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&[entry("node_modules", "/r", true)]));
        assert!(tree.children("/r").is_empty());
        tree.set_scope(TreeScope {
            show_gitignored: true,
            ..scope("/r")
        });
        assert!(!tree.is_loaded("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&[entry("node_modules", "/r", true)]));
        assert_eq!(names(tree.children("/r")), vec!["node_modules"]);
    }

    #[test]
    fn one_failed_directory_keeps_unrelated_buckets() {
        let mut tree = FilesTree::new(scope("/r"));
        let root = start(&mut tree, "/r");
        tree.finish_load(&root, Ok(&[entry("a", "/r", true), entry("b", "/r", true)]));
        let a = start(&mut tree, "/r/a");
        let b = start(&mut tree, "/r/b");
        tree.finish_load(&b, Ok(&[entry("x.ts", "/r/b", false)]));
        assert_eq!(
            tree.finish_load(&a, Err(failure("EACCES"))),
            FinishOutcome::Failed {
                message: "EACCES".into()
            }
        );
        assert!(matches!(
            tree.dir_state("/r/a"),
            DirState::Failed {
                message: "EACCES",
                ..
            }
        ));
        assert!(!tree.is_loaded("/r/a"));
        assert_eq!(names(tree.children("/r/b")), vec!["x.ts"]);
        assert_eq!(names(tree.children("/r")), vec!["a", "b"]);
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_listing_beside_the_error() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&[entry("a.ts", "/r", false)]));
        let t = tree.begin_refresh("/r").unwrap();
        tree.finish_load(&t, Err(failure("boom")));
        match tree.dir_state("/r") {
            DirState::Failed { message, stale } => {
                assert_eq!(message, "boom");
                assert_eq!(names(stale), vec!["a.ts"]);
            }
            other => panic!("{other:?}"),
        }
        // A later success clears the error.
        let t = tree.begin_refresh("/r").unwrap();
        tree.finish_load(&t, Ok(&[entry("a.ts", "/r", false)]));
        assert!(matches!(tree.dir_state("/r"), DirState::Loaded(_)));
        assert_eq!(tree.root_error(), None);
    }

    #[test]
    fn a_vanished_subdirectory_is_removed_but_a_missing_root_is_an_error() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r/gone");
        let not_found = LoadFailure {
            not_found: true,
            message: "Directory not found".into(),
        };
        assert_eq!(
            tree.finish_load(&t, Err(not_found.clone())),
            FinishOutcome::DirectoryRemoved {
                path: "/r/gone".into()
            }
        );
        assert_eq!(tree.dir_state("/r/gone"), DirState::NotLoaded);
        let t = start(&mut tree, "/r");
        assert!(matches!(
            tree.finish_load(&t, Err(not_found)),
            FinishOutcome::Failed { .. }
        ));
        assert_eq!(tree.root_error(), Some("Directory not found"));
        assert!(!tree.has_tree());
    }

    #[test]
    fn disabled_and_hidden_surfaces_issue_nothing() {
        let mut tree = FilesTree::new(scope("/r"));
        tree.set_enabled(false);
        assert_eq!(tree.begin_load("/r"), LoadStart::Skip);
        assert!(tree.begin_refresh("/r").is_none());
        assert!(tree.refresh_root().is_none());
        tree.set_enabled(true);
        tree.set_visible(false);
        assert!(tree.poll_targets(&["/r/a".into()]).is_empty());
        assert_eq!(tree.reactivation_targets(&[]), Reactivation::default());
        // Still loads on demand while hidden (activeDirectory/reveal).
        assert!(matches!(tree.begin_load("/r"), LoadStart::Start(_)));
    }

    #[test]
    fn polling_skips_directories_that_are_loading() {
        let mut tree = FilesTree::new(scope("/r"));
        let expanded = vec!["/r/a".to_string(), "/r/b".to_string()];
        let _running = start(&mut tree, "/r/a");
        assert_eq!(tree.poll_targets(&expanded), vec!["/r/b".to_string()]);
    }

    #[test]
    fn reactivation_loads_root_or_refreshes_expanded_once() {
        let mut tree = FilesTree::new(scope("/r"));
        assert_eq!(
            tree.reactivation_targets(&[]),
            Reactivation {
                load_root: true,
                refresh: vec![]
            }
        );
        let _running = start(&mut tree, "/r");
        let expanded = vec!["/r".to_string(), "/r/a".to_string()];
        assert_eq!(
            tree.reactivation_targets(&expanded),
            Reactivation {
                load_root: false,
                refresh: vec!["/r/a".to_string()]
            }
        );
    }

    #[test]
    fn refresh_root_resets_and_reloads() {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&[entry("a", "/r", true)]));
        let t = start(&mut tree, "/r/a");
        let root = tree.refresh_root().unwrap();
        assert_eq!(root.directory, "/r");
        assert!(tree.children("/r").is_empty());
        assert_eq!(tree.finish_load(&t, Ok(&[])), FinishOutcome::Stale);
    }

    fn sample_tree() -> FilesTree {
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(
            &t,
            Ok(&[
                entry("src", "/r", true),
                entry("docs", "/r", true),
                entry("a.ts", "/r", false),
            ]),
        );
        let t = start(&mut tree, "/r/src");
        tree.finish_load(
            &t,
            Ok(&[entry("lib", "/r/src", true), entry("m.ts", "/r/src", false)]),
        );
        tree
    }

    fn set(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn rows_flatten_expanded_directories_in_order() {
        let tree = sample_tree();
        let rows = tree.rows(&set(&["/r/src"]));
        let flat: Vec<(String, usize)> = rows
            .iter()
            .map(|r| (r.path().unwrap().to_owned(), r.depth()))
            .collect();
        assert_eq!(
            flat,
            vec![
                ("/r/docs".into(), 0),
                ("/r/src".into(), 0),
                ("/r/src/lib".into(), 1),
                ("/r/src/m.ts".into(), 1),
                ("/r/a.ts".into(), 0),
            ]
        );
        // Collapsed: children are not rows.
        assert_eq!(tree.rows(&HashSet::new()).len(), 3);
    }

    #[test]
    fn rows_mark_loading_and_show_load_errors_before_stale_children() {
        let mut tree = sample_tree();
        let rows = tree.rows(&set(&["/r/docs"]));
        assert!(matches!(
            &rows[0],
            TreeRow::Node {
                loading: true,
                expanded: true,
                ..
            }
        ));
        let t = tree.begin_refresh("/r/src").unwrap();
        tree.finish_load(&t, Err(failure("EIO")));
        let rows = tree.rows(&set(&["/r/src"]));
        assert!(matches!(&rows[1], TreeRow::Node { .. }));
        assert!(
            matches!(&rows[2], TreeRow::LoadError { directory, message, depth: 1 } if directory == "/r/src" && message == "EIO")
        );
        assert_eq!(rows[3].path(), Some("/r/src/lib"));
        assert_eq!(row_index(&rows, "/r/a.ts"), Some(5));
        assert_eq!(row_index(&rows, "/nope"), None);
    }

    #[test]
    fn keyboard_up_down_home_end() {
        let tree = sample_tree();
        let rows = tree.rows(&set(&["/r/src"]));
        let down = |c: Option<&str>| navigate(&rows, c, NavKey::Down).cursor;
        assert_eq!(down(None).as_deref(), Some("/r/docs"));
        assert_eq!(down(Some("/r/docs")).as_deref(), Some("/r/src"));
        assert_eq!(down(Some("/r/a.ts")).as_deref(), Some("/r/a.ts"));
        assert_eq!(
            navigate(&rows, None, NavKey::Up).cursor.as_deref(),
            Some("/r/a.ts")
        );
        assert_eq!(
            navigate(&rows, Some("/r/docs"), NavKey::Up)
                .cursor
                .as_deref(),
            Some("/r/docs")
        );
        assert_eq!(
            navigate(&rows, Some("/r/src"), NavKey::Home)
                .cursor
                .as_deref(),
            Some("/r/docs")
        );
        assert_eq!(
            navigate(&rows, Some("/r/src"), NavKey::End)
                .cursor
                .as_deref(),
            Some("/r/a.ts")
        );
        assert_eq!(navigate(&[], None, NavKey::Down).cursor, None);
    }

    #[test]
    fn keyboard_left_right_enter() {
        let tree = sample_tree();
        let rows = tree.rows(&set(&["/r/src"]));
        // Right on a collapsed directory expands it; on an expanded one goes to the first child.
        assert_eq!(
            navigate(&rows, Some("/r/docs"), NavKey::Right).action,
            NavAction::Expand("/r/docs".into())
        );
        let into = navigate(&rows, Some("/r/src"), NavKey::Right);
        assert_eq!(
            (into.cursor.as_deref(), into.action),
            (Some("/r/src/lib"), NavAction::None)
        );
        // Right on a file does nothing.
        assert_eq!(
            navigate(&rows, Some("/r/a.ts"), NavKey::Right).action,
            NavAction::None
        );
        // Left collapses an expanded directory, otherwise goes to the parent.
        assert_eq!(
            navigate(&rows, Some("/r/src"), NavKey::Left).action,
            NavAction::Collapse("/r/src".into())
        );
        let up = navigate(&rows, Some("/r/src/m.ts"), NavKey::Left);
        assert_eq!(
            (up.cursor.as_deref(), up.action),
            (Some("/r/src"), NavAction::None)
        );
        let top = navigate(&rows, Some("/r/a.ts"), NavKey::Left);
        assert_eq!(
            (top.cursor.as_deref(), top.action),
            (Some("/r/a.ts"), NavAction::None)
        );
        // Enter opens files and toggles directories.
        assert_eq!(
            navigate(&rows, Some("/r/a.ts"), NavKey::Enter).action,
            NavAction::Open("/r/a.ts".into())
        );
        assert_eq!(
            navigate(&rows, Some("/r/src"), NavKey::Enter).action,
            NavAction::Collapse("/r/src".into())
        );
        assert_eq!(
            navigate(&rows, Some("/r/docs"), NavKey::Enter).action,
            NavAction::Expand("/r/docs".into())
        );
    }

    #[test]
    fn keyboard_skips_error_rows_and_right_on_empty_expanded_dir_stays() {
        let mut tree = sample_tree();
        let t = tree.begin_refresh("/r/src").unwrap();
        tree.finish_load(&t, Err(failure("EIO")));
        let rows = tree.rows(&set(&["/r/src"]));
        assert_eq!(
            navigate(&rows, Some("/r/src"), NavKey::Down)
                .cursor
                .as_deref(),
            Some("/r/src/lib")
        );
        let mut tree = FilesTree::new(scope("/r"));
        let t = start(&mut tree, "/r");
        tree.finish_load(&t, Ok(&[entry("e", "/r", true)]));
        let t = start(&mut tree, "/r/e");
        tree.finish_load(&t, Ok(&[]));
        let rows = tree.rows(&set(&["/r/e"]));
        assert_eq!(
            navigate(&rows, Some("/r/e"), NavKey::Right)
                .cursor
                .as_deref(),
            Some("/r/e")
        );
    }

    #[test]
    fn reveal_paths_cover_ancestors_and_optionally_the_target() {
        assert_eq!(
            reveal_paths("/r", "/r/a/b/c.ts", false),
            vec!["/r/a", "/r/a/b"]
        );
        assert_eq!(reveal_paths("/r", "/r/a/b", true), vec!["/r/a", "/r/a/b"]);
        assert!(reveal_paths("/r", "/other/x", false).is_empty());
        let tree = sample_tree();
        let paths = reveal_paths("/r", "/r/src/lib/x.ts", false);
        assert_eq!(tree.unloaded(&paths), vec![&"/r/src/lib".to_string()]);
    }

    #[test]
    fn file_node_for_a_path() {
        let node = FileNode::file_at("/r/src/Main.RS");
        assert_eq!(
            (node.name.as_str(), node.extension.as_deref()),
            ("Main.RS", Some("rs"))
        );
    }

    #[test]
    fn failure_from_error_detects_not_found() {
        let e =
            pc_client::ClientError::from_response(404, r#"{"error":"Directory not found"}"#, None);
        let f = LoadFailure::from_error(&e);
        assert!(f.not_found);
        assert_eq!(f.message, "Directory not found");
        let f = LoadFailure::from_error(&pc_client::ClientError::Timeout);
        assert!(!f.not_found);
    }
}
