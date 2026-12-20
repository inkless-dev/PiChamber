//! What one store call changed, for views and for the caller's scheduler.

use pc_protocol::payloads::{CatalogPayload, OpenUrlPayload};

/// Why an event or response was not applied.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Outcome {
    #[default]
    Applied,
    /// Sequence at or below the session cursor (replay overlap, duplicate).
    Duplicate,
    /// The session is deleted; nothing may resurrect it.
    Tombstoned,
    /// A draft session's event (`draft: true`); never reduced.
    Draft,
    /// Stamped with an epoch other than the established one. The caller
    /// verifies with a health probe and calls `Store::on_epoch_changed`.
    ForeignEpoch { expected: String, got: String },
    /// No epoch while one is established: its lifetime cannot be proven.
    Unstamped,
}

/// Effects on one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChange {
    pub session_id: String,
    /// Earliest message index whose row must be re-projected. `None` when
    /// only session-level state (lifecycle, model, extension state) changed.
    pub dirty_from: Option<usize>,
    /// Only text or thinking grew by appending; `summary_version` is
    /// unchanged and views may patch the growing row in place.
    pub text_only: bool,
    pub version: u64,
    pub summary_version: u64,
}

/// Result of one store call.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Changes {
    pub outcome: Outcome,
    pub sessions: Vec<SessionChange>,
    /// Catalog rows (titles, lifecycle mirror, membership) changed.
    pub catalog_changed: bool,
    /// Sessions whose transcript should be fetched again (`getSession`),
    /// in priority order. Also queued in the recovery list.
    pub needs_rehydrate: Vec<String>,
    /// A `resync: true` snapshot or epoch change queued a recovery pass; the
    /// caller also re-lists every known directory.
    pub resync: bool,
    /// Sessions deleted by this call (tombstoned).
    pub deleted: Vec<String>,
    /// Sessions whose transcript was dropped (eviction, epoch reset, move).
    pub dropped: Vec<String>,
    /// `session.openUrl` requests to surface (device side effect).
    pub open_requests: Vec<OpenUrlPayload>,
    /// `session.archive` that disagrees with the catalog row: re-list its
    /// directory.
    pub relist_directories: Vec<String>,
    /// `extension.catalog` by folder: which catalogs to load again (`providers`, `commands`,
    /// `resources`), merged across the batch.
    pub catalog_reloads: Vec<(String, CatalogPayload)>,
}

impl Changes {
    pub(crate) fn rejected(outcome: Outcome) -> Self {
        Self {
            outcome,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
            && !self.catalog_changed
            && self.needs_rehydrate.is_empty()
            && !self.resync
            && self.deleted.is_empty()
            && self.dropped.is_empty()
            && self.open_requests.is_empty()
            && self.relist_directories.is_empty()
            && self.catalog_reloads.is_empty()
    }

    /// Note an `extension.catalog` for `directory`; flags for one folder are OR-ed.
    pub(crate) fn push_catalog_reload(&mut self, directory: &str, payload: CatalogPayload) {
        let or =
            |a: Option<bool>, b: Option<bool>| (a == Some(true) || b == Some(true)).then_some(true);
        match self
            .catalog_reloads
            .iter_mut()
            .find(|(d, _)| d == directory)
        {
            Some((_, p)) => {
                p.providers = or(p.providers, payload.providers);
                p.resources = or(p.resources, payload.resources);
                p.commands = or(p.commands, payload.commands);
            }
            None => self.catalog_reloads.push((directory.to_owned(), payload)),
        }
    }

    pub fn session(&self, id: &str) -> Option<&SessionChange> {
        self.sessions.iter().find(|s| s.session_id == id)
    }

    pub(crate) fn push_rehydrate(&mut self, id: &str) {
        if !self.needs_rehydrate.iter().any(|s| s == id) {
            self.needs_rehydrate.push(id.to_owned());
        }
    }

    /// Fold `other` into `self` (batch application).
    pub fn merge(&mut self, other: Changes) {
        if self.outcome == Outcome::Applied || other.outcome != Outcome::Applied {
            self.outcome = other.outcome;
        }
        for change in other.sessions {
            match self
                .sessions
                .iter_mut()
                .find(|s| s.session_id == change.session_id)
            {
                Some(existing) => {
                    existing.dirty_from = match (existing.dirty_from, change.dirty_from) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    existing.text_only &= change.text_only;
                    existing.version = change.version;
                    existing.summary_version = change.summary_version;
                }
                None => self.sessions.push(change),
            }
        }
        self.catalog_changed |= other.catalog_changed;
        for id in other.needs_rehydrate {
            self.push_rehydrate(&id);
        }
        self.resync |= other.resync;
        self.deleted.extend(other.deleted);
        self.dropped.extend(other.dropped);
        self.open_requests.extend(other.open_requests);
        for directory in other.relist_directories {
            if !self.relist_directories.contains(&directory) {
                self.relist_directories.push(directory);
            }
        }
        for (directory, payload) in other.catalog_reloads {
            self.push_catalog_reload(&directory, payload);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_reloads_merge_per_folder() {
        let flags = |providers, commands| CatalogPayload {
            providers,
            resources: None,
            commands,
        };
        let mut a = Changes::default();
        a.push_catalog_reload("/a", flags(Some(true), None));
        let mut b = Changes::default();
        b.push_catalog_reload("/a", flags(Some(false), Some(true)));
        b.push_catalog_reload("/b", flags(None, Some(true)));
        a.merge(b);
        assert_eq!(
            a.catalog_reloads,
            vec![
                ("/a".to_owned(), flags(Some(true), Some(true))),
                ("/b".to_owned(), flags(None, Some(true))),
            ]
        );
        assert!(!a.is_empty());
    }
}
