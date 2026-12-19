//! [`IndexMutationQueue`]: one stage/unstage request at a time, in click
//! order, with consecutive same-direction clicks merged into one request.
//! Port of `components/views/git/gitIndexMutationQueue.ts`, made
//! synchronous: the caller runs the request [`start_next`] hands out and
//! reports back with [`finish`].
//!
//! [`start_next`]: IndexMutationQueue::start_next
//! [`finish`]: IndexMutationQueue::finish

use std::collections::VecDeque;

use crate::model::GitStatus;
use crate::status::IndexDirection;

/// One stage or unstage request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexMutation {
    pub directory: String,
    pub direction: IndexDirection,
    /// Unique, in first-click order.
    pub paths: Vec<String>,
    /// Status to restore if the request fails (the pre-optimistic status).
    pub rollback: Option<GitStatus>,
}

impl IndexMutation {
    pub fn new(directory: impl Into<String>, direction: IndexDirection, paths: &[&str]) -> Self {
        let mut mutation = Self {
            directory: directory.into(),
            direction,
            paths: Vec::new(),
            rollback: None,
        };
        mutation.add_paths(paths.iter().copied());
        mutation
    }

    pub fn with_rollback(mut self, rollback: Option<GitStatus>) -> Self {
        self.rollback = rollback;
        self
    }

    fn add_paths<'a>(&mut self, paths: impl Iterator<Item = &'a str>) {
        for path in paths {
            if !self.paths.iter().any(|p| p == path) {
                self.paths.push(path.to_owned());
            }
        }
    }
}

/// See the module docs.
#[derive(Debug, Default)]
pub struct IndexMutationQueue {
    queued: VecDeque<IndexMutation>,
    running: bool,
}

impl IndexMutationQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a request, merging it into the last queued one when that has
    /// the same directory and direction (the earlier rollback is kept).
    pub fn enqueue(&mut self, mutation: IndexMutation) {
        if let Some(last) = self.queued.back_mut()
            && last.directory == mutation.directory
            && last.direction == mutation.direction
        {
            last.add_paths(mutation.paths.iter().map(String::as_str));
            return;
        }
        self.queued.push_back(mutation);
    }

    /// The next request to run, or `None` while one is running or nothing
    /// is queued. The queue counts as running until [`Self::finish`].
    pub fn start_next(&mut self) -> Option<IndexMutation> {
        if self.running {
            return None;
        }
        let next = self.queued.pop_front()?;
        self.running = true;
        Some(next)
    }

    /// The running request ended (success or failure). Returns whether
    /// more are queued, so the caller can schedule the next flush.
    pub fn finish(&mut self) -> bool {
        self.running = false;
        !self.queued.is_empty()
    }

    /// Drop everything queued (not the running request).
    pub fn clear(&mut self) {
        self.queued.clear();
    }

    /// Queued requests, not counting the running one.
    pub fn len(&self) -> usize {
        self.queued.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queued.is_empty()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// `hasPendingIndexMutation`'s queue half: queued or running.
    pub fn is_busy(&self) -> bool {
        self.running || !self.queued.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // gitIndexMutationQueue.test.ts (4 tests)

    #[test]
    fn coalesces_consecutive_mutations_with_same_directory_and_direction() {
        let mut queue = IndexMutationQueue::new();
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Stage,
            &["a.ts"],
        ));
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Stage,
            &["b.ts", "a.ts"],
        ));
        let first = queue.start_next().unwrap();
        assert_eq!(first.direction, IndexDirection::Stage);
        assert_eq!(first.paths, vec!["a.ts", "b.ts"]);
        assert!(!queue.finish());
        assert_eq!(queue.start_next(), None);
    }

    #[test]
    fn serializes_mutations_and_preserves_alternating_direction_order() {
        let mut queue = IndexMutationQueue::new();
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Stage,
            &["a.ts"],
        ));
        let first = queue.start_next().unwrap();
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Unstage,
            &["a.ts"],
        ));
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Stage,
            &["b.ts"],
        ));
        // One at a time.
        assert_eq!(queue.start_next(), None);
        assert!(queue.is_busy());
        assert_eq!(first.paths, vec!["a.ts"]);
        assert!(queue.finish());
        let second = queue.start_next().unwrap();
        assert_eq!(
            (second.direction, second.paths),
            (IndexDirection::Unstage, vec!["a.ts".to_owned()])
        );
        assert!(queue.finish());
        let third = queue.start_next().unwrap();
        assert_eq!(
            (third.direction, third.paths),
            (IndexDirection::Stage, vec!["b.ts".to_owned()])
        );
        assert!(!queue.finish());
        assert!(!queue.is_busy());
    }

    #[test]
    fn completes_failed_mutations_and_continues_the_queue() {
        let mut queue = IndexMutationQueue::new();
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Stage,
            &["a.ts"],
        ));
        queue.enqueue(IndexMutation::new(
            "/repo",
            IndexDirection::Unstage,
            &["b.ts"],
        ));
        let failed = queue.start_next().unwrap();
        assert_eq!(failed.paths, vec!["a.ts"]);
        // The caller reports the failure and rolls back; the queue moves on.
        assert!(queue.finish());
        assert_eq!(queue.start_next().unwrap().paths, vec!["b.ts"]);
    }

    #[test]
    fn passes_rollback_to_the_runner() {
        let rollback = GitStatus {
            current: Some(Some("main".into())),
            ..GitStatus::default()
        };
        let mut queue = IndexMutationQueue::new();
        queue.enqueue(
            IndexMutation::new("/repo", IndexDirection::Stage, &["a.ts"])
                .with_rollback(Some(rollback.clone())),
        );
        assert_eq!(queue.start_next().unwrap().rollback, Some(rollback));
    }

    #[test]
    fn different_directories_do_not_merge() {
        let mut queue = IndexMutationQueue::new();
        queue.enqueue(IndexMutation::new("/a", IndexDirection::Stage, &["x"]));
        queue.enqueue(IndexMutation::new("/b", IndexDirection::Stage, &["x"]));
        assert_eq!(queue.len(), 2);
        queue.clear();
        assert!(queue.is_empty());
    }
}
