//! Bounded registry of live notification handles by tag
//! (`packages/electron/notification-tags.mjs`).
//!
//! The shell owns the OS handles (`H`) and closes them; this type only owns
//! the bookkeeping. Methods that would close a handle in the JS version
//! return it instead, so the caller closes it.

use std::collections::VecDeque;

pub const MAX_NOTIFICATION_TAG_ENTRIES: usize = 20;
pub const INPUT_NOTIFICATION_TAG_PREFIX: &str = "pichamber:input:";

/// Only needs-input notifications are tracked for programmatic close.
/// Completion and error notifications carry unique tags; tracking them would
/// evict (and force-close) the oldest still-unread notification past the
/// bound.
pub fn is_closeable_input_notification(tag: &str, kind: &str) -> bool {
    kind == "input"
        && tag
            .trim()
            .strip_prefix(INPUT_NOTIFICATION_TAG_PREFIX)
            .is_some_and(|rest| !rest.is_empty())
}

#[derive(Debug)]
pub struct NotificationTagRegistry<H> {
    limit: usize,
    /// Oldest first.
    entries: VecDeque<(String, H)>,
}

impl<H> Default for NotificationTagRegistry<H> {
    fn default() -> Self {
        Self {
            limit: MAX_NOTIFICATION_TAG_ENTRIES,
            entries: VecDeque::new(),
        }
    }
}

impl<H: PartialEq> NotificationTagRegistry<H> {
    /// A zero limit falls back to the default, like the JS version.
    pub fn new(max_entries: usize) -> Self {
        Self {
            limit: if max_entries > 0 {
                max_entries
            } else {
                MAX_NOTIFICATION_TAG_ENTRIES
            },
            entries: VecDeque::new(),
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.entries.iter().position(|(k, _)| k == key)
    }

    /// Register `handle` under `tag` (refreshing recency). Returns handles the
    /// caller must now close: the orphaned handle of a re-used tag (the OS
    /// replaces same-tag notifications) and any entries evicted past the
    /// bound (they could never be closed by tag again).
    #[must_use = "returned handles must be closed"]
    pub fn set(&mut self, tag: &str, handle: H) -> Vec<H> {
        let key = tag.trim();
        let mut to_close = Vec::new();
        if key.is_empty() {
            return to_close;
        }
        if let Some(i) = self.position(key)
            && let Some((_, existing)) = self.entries.remove(i)
            && existing != handle
        {
            to_close.push(existing);
        }
        self.entries.push_back((key.to_owned(), handle));
        while self.entries.len() > self.limit {
            if let Some((_, evicted)) = self.entries.pop_front() {
                to_close.push(evicted);
            }
        }
        to_close
    }

    pub fn get(&self, tag: &str) -> Option<&H> {
        let key = tag.trim();
        self.entries.iter().find(|(k, _)| k == key).map(|(_, h)| h)
    }

    /// Remove and return the handle for `tag`.
    pub fn take(&mut self, tag: &str) -> Option<H> {
        let i = self.position(tag.trim())?;
        self.entries.remove(i).map(|(_, h)| h)
    }

    /// `remove`: forget `tag` without returning the handle.
    pub fn remove(&mut self, tag: &str) -> bool {
        self.take(tag).is_some()
    }

    /// Delete `tag` only while it still maps to `handle`, so a stale
    /// close/click handler cannot orphan the newer notification re-using it.
    pub fn release(&mut self, tag: &str, handle: &H) -> bool {
        let key = tag.trim();
        match self.position(key) {
            Some(i) if self.entries[i].1 == *handle => {
                self.entries.remove(i);
                true
            }
            _ => false,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_input_tags_are_closeable() {
        assert!(is_closeable_input_notification(
            "pichamber:input:s1:1",
            "input"
        ));
        assert!(is_closeable_input_notification(
            "  pichamber:input:s1:1 ",
            "input"
        ));
        assert!(!is_closeable_input_notification(
            "pichamber:input:",
            "input"
        ));
        assert!(!is_closeable_input_notification(
            "pichamber:completion:s1:1",
            "input"
        ));
        assert!(!is_closeable_input_notification(
            "pichamber:input:s1:1",
            "completion"
        ));
        assert!(!is_closeable_input_notification("", "input"));
    }

    #[test]
    fn set_get_take_and_blank_tags() {
        let mut r = NotificationTagRegistry::default();
        assert!(r.set("  ", 1).is_empty());
        assert!(r.is_empty());
        assert!(r.set(" a ", 1).is_empty());
        assert_eq!(r.get("a"), Some(&1));
        assert_eq!(r.take("a"), Some(1));
        assert_eq!(r.take("a"), None);
        assert!(!r.remove("a"));
    }

    #[test]
    fn reusing_a_tag_returns_the_orphan_and_refreshes_recency() {
        let mut r = NotificationTagRegistry::new(2);
        assert!(r.set("a", 1).is_empty());
        assert!(r.set("b", 2).is_empty());
        assert_eq!(r.set("a", 3), [1]);
        // `a` is newest now, so `b` is evicted by `c`.
        assert_eq!(r.set("c", 4), [2]);
        assert_eq!(r.get("a"), Some(&3));
        assert_eq!(r.len(), 2);
        // The same handle again is not an orphan.
        assert!(r.set("a", 3).is_empty());
    }

    #[test]
    fn evicts_oldest_past_the_bound_and_defaults_bad_limits() {
        let mut r = NotificationTagRegistry::new(0);
        for i in 0..MAX_NOTIFICATION_TAG_ENTRIES {
            assert!(r.set(&format!("t{i}"), i).is_empty());
        }
        assert_eq!(r.set("new", 999), [0]);
        assert_eq!(r.len(), MAX_NOTIFICATION_TAG_ENTRIES);
        assert!(r.get("t0").is_none());
    }

    #[test]
    fn release_only_removes_the_matching_handle() {
        let mut r = NotificationTagRegistry::default();
        let _ = r.set("a", 1);
        let _ = r.set("a", 2);
        assert!(!r.release("a", &1));
        assert!(r.release("a", &2));
        assert!(!r.release("a", &2));
        let _ = r.set("b", 5);
        r.clear();
        assert!(r.is_empty());
    }
}
