//! Project file search for the Files panel, ported from
//! `useFilesViewSearch.ts`: request policy, result filtering and stale
//! rejection. The request itself is `HttpClient::find_files`
//! (`GET /api/fs/find`).
//!
//! Policy: hidden files are always searched; desktop follows the
//! gitignored preference (`respectGitignore` when it is off), mobile never
//! respects gitignore; at most 150 hits on desktop and 40 on mobile; the
//! query is sent 200 ms after typing stops.
//!
//! A failed search is local: `failed` is set and the results are empty,
//! but it does not touch the directory tree, and the panel must say "search
//! failed" rather than "no matches".

use std::time::Duration;

use pc_client::api_composer::FileSearch;
use pc_protocol::composer::{FileSearchHit, FileSearchKind};

use crate::path::{is_always_hidden_path, normalize_path, should_ignore_path};
use crate::tree::{Chrome, FileNode, NodeKind};

/// Quiet time after the last keystroke before a search is sent.
pub const DEBOUNCE: Duration = Duration::from_millis(200);
/// Most hits on desktop.
pub const DESKTOP_LIMIT: u32 = 150;
/// Most hits on mobile.
pub const MOBILE_LIMIT: u32 = 40;

/// One search to run. Borrow it as [`FileSearch`] with
/// [`as_search`](Self::as_search).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTicket {
    id: u64,
    pub directory: String,
    pub query: String,
    pub limit: u32,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
}

impl SearchTicket {
    pub fn as_search(&self) -> FileSearch<'_> {
        FileSearch {
            directory: &self.directory,
            query: &self.query,
            limit: self.limit,
            kind: FileSearchKind::File,
            include_hidden: self.include_hidden,
            respect_gitignore: self.respect_gitignore,
        }
    }
}

/// Hits to rows: `.git` content always dropped, `node_modules` dropped
/// unless gitignored files are shown.
pub fn filter_hits(hits: Vec<FileSearchHit>, show_gitignored: bool) -> Vec<FileNode> {
    hits.into_iter()
        .filter(|h| {
            !is_always_hidden_path(if h.relative_path.is_empty() {
                &h.path
            } else {
                &h.relative_path
            })
        })
        .filter(|h| show_gitignored || !should_ignore_path(&h.path))
        .map(|h| FileNode {
            name: h.name,
            path: normalize_path(&h.path),
            kind: NodeKind::File,
            extension: h.extension,
            relative_path: Some(h.relative_path),
            size: None,
        })
        .collect()
}

/// What the panel renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchView<'a> {
    pub results: &'a [FileNode],
    /// True from the first keystroke until results for the current query
    /// land (covers the debounce window).
    pub searching: bool,
    /// The last search failed; `results` is empty but says nothing about
    /// matches.
    pub failed: bool,
}

/// See the module docs.
#[derive(Debug)]
pub struct SearchModel {
    chrome: Chrome,
    show_gitignored: bool,
    directory: String,
    query: String,
    debounced: String,
    next_id: u64,
    current: Option<u64>,
    results: Vec<FileNode>,
    searching: bool,
    failed: bool,
}

impl SearchModel {
    pub fn new(chrome: Chrome) -> Self {
        Self {
            chrome,
            show_gitignored: false,
            directory: String::new(),
            query: String::new(),
            debounced: String::new(),
            next_id: 0,
            current: None,
            results: Vec::new(),
            searching: false,
            failed: false,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Typing. Schedule [`fire`](Self::fire) after [`DEBOUNCE`].
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
    }

    /// The directory searched (the project root, or the mobile browser's
    /// current directory) or the gitignored preference changed. Returns
    /// whether a search should be fired now.
    pub fn set_context(&mut self, directory: &str, show_gitignored: bool) -> bool {
        if self.directory == directory && self.show_gitignored == show_gitignored {
            return false;
        }
        self.directory = directory.to_owned();
        self.show_gitignored = show_gitignored;
        true
    }

    fn pending(&self) -> bool {
        let q = self.query.trim();
        !q.is_empty() && q != self.debounced.trim()
    }

    /// The debounce timer elapsed (or the context changed): adopt the
    /// current query. Returns the search to run, or `None` after clearing
    /// the results for an empty query or directory.
    pub fn fire(&mut self) -> Option<SearchTicket> {
        self.debounced = self.query.clone();
        let query = self.debounced.trim().to_owned();
        self.current = None;
        if self.directory.is_empty() || query.is_empty() {
            self.results.clear();
            self.searching = false;
            self.failed = false;
            return None;
        }
        self.next_id += 1;
        self.current = Some(self.next_id);
        self.searching = true;
        self.failed = false;
        Some(SearchTicket {
            id: self.next_id,
            directory: self.directory.clone(),
            query,
            limit: if self.chrome == Chrome::Mobile {
                MOBILE_LIMIT
            } else {
                DESKTOP_LIMIT
            },
            include_hidden: true,
            respect_gitignore: self.chrome == Chrome::Desktop && !self.show_gitignored,
        })
    }

    /// Report the `find_files` answer. Returns false when it was stale.
    pub fn finish(
        &mut self,
        ticket: &SearchTicket,
        result: Result<Vec<FileSearchHit>, pc_client::ClientError>,
    ) -> bool {
        if self.current != Some(ticket.id) {
            return false;
        }
        match result {
            Ok(hits) => {
                self.results = filter_hits(hits, self.show_gitignored);
                self.failed = false;
            }
            Err(_) => {
                self.results.clear();
                self.failed = true;
            }
        }
        self.searching = false;
        true
    }

    pub fn view(&self) -> SearchView<'_> {
        let pending = self.pending();
        SearchView {
            results: &self.results,
            searching: self.searching || pending,
            failed: self.failed && !pending,
        }
    }

    /// A non-blank query replaces the tree with results.
    pub fn is_active(&self) -> bool {
        !self.query.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(rel: &str) -> FileSearchHit {
        FileSearchHit {
            name: rel.rsplit('/').next().unwrap().into(),
            path: format!("/r/{rel}"),
            relative_path: rel.into(),
            extension: rel.rsplit_once('.').map(|(_, e)| e.into()),
        }
    }

    fn model() -> SearchModel {
        let mut m = SearchModel::new(Chrome::Desktop);
        assert!(m.set_context("/r", false));
        m
    }

    #[test]
    fn policy_follows_chrome_and_gitignore_preference() {
        let mut m = model();
        m.set_query(" foo ");
        let t = m.fire().unwrap();
        assert_eq!(
            (
                t.query.as_str(),
                t.limit,
                t.include_hidden,
                t.respect_gitignore
            ),
            ("foo", 150, true, true)
        );
        assert_eq!(t.as_search().kind, FileSearchKind::File);
        m.set_context("/r", true);
        assert!(!m.fire().unwrap().respect_gitignore);
        let mut mobile = SearchModel::new(Chrome::Mobile);
        mobile.set_context("/r", false);
        mobile.set_query("x");
        let t = mobile.fire().unwrap();
        assert_eq!((t.limit, t.respect_gitignore), (40, false));
    }

    #[test]
    fn filters_git_and_node_modules() {
        let hits = vec![
            hit("src/a.ts"),
            hit(".git/config"),
            hit("node_modules/x/y.js"),
            hit(".github/w.yml"),
        ];
        let shown = filter_hits(hits.clone(), false);
        assert_eq!(
            shown.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(),
            vec!["/r/src/a.ts", "/r/.github/w.yml"]
        );
        assert_eq!(shown[0].relative_path.as_deref(), Some("src/a.ts"));
        assert_eq!(shown[0].extension.as_deref(), Some("ts"));
        let all = filter_hits(hits, true);
        assert_eq!(all.len(), 3, "node_modules shown, .git never");
    }

    #[test]
    fn searching_covers_the_debounce_window() {
        let mut m = model();
        m.set_query("fo");
        assert!(m.view().searching, "typed but not yet sent");
        let t = m.fire().unwrap();
        assert!(m.view().searching);
        m.finish(&t, Ok(vec![hit("foo.rs")]));
        let v = m.view();
        assert!(!v.searching && !v.failed);
        assert_eq!(v.results.len(), 1);
        m.set_query("foo");
        assert!(m.view().searching, "new text before the next fire");
    }

    #[test]
    fn a_failed_search_is_not_no_matches() {
        let mut m = model();
        m.set_query("foo");
        let t = m.fire().unwrap();
        m.finish(&t, Err(pc_client::ClientError::Timeout));
        let v = m.view();
        assert!(v.failed && v.results.is_empty() && !v.searching);
        // Typing again hides the failure until the next answer.
        m.set_query("fooo");
        assert!(!m.view().failed);
    }

    #[test]
    fn stale_answers_are_ignored() {
        let mut m = model();
        m.set_query("a");
        let old = m.fire().unwrap();
        m.set_query("ab");
        let new = m.fire().unwrap();
        assert!(!m.finish(&old, Ok(vec![hit("old.rs")])));
        assert!(m.view().results.is_empty());
        assert!(m.finish(&new, Ok(vec![hit("new.rs")])));
        assert_eq!(m.view().results[0].name, "new.rs");
        // Clearing the query invalidates a running search.
        m.set_query("abc");
        let running = m.fire().unwrap();
        m.set_query("");
        assert!(m.fire().is_none());
        assert!(!m.finish(&running, Ok(vec![hit("late.rs")])));
        assert!(m.view().results.is_empty());
        assert!(!m.is_active());
    }

    #[test]
    fn no_directory_means_no_request() {
        let mut m = SearchModel::new(Chrome::Desktop);
        m.set_query("x");
        assert!(m.fire().is_none());
        assert!(!m.set_context("", false));
    }
}
