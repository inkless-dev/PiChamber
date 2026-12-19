//! The queue the socket thread fills and the UI drains per frame, shaped
//! like `pc_client::Inbox`: push from any thread, a waker when the queue
//! goes from empty to non-empty, budgeted drains.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::protocol::{ErrorMessage, Snapshot};

/// Called (from the socket thread) when the inbox goes from empty to
/// non-empty. Typically requests a frame.
pub type Waker = Box<dyn Fn() + Send + Sync>;

/// Live output larger than this is not merged further, so one drained item
/// stays a bounded amount of parsing work.
pub const MAX_MERGED_OUTPUT: usize = 256 * 1024;

/// What the connection reports.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// The socket opened (`reconnect` after the first time). Snapshots for
    /// every attached terminal follow.
    Connected { reconnect: bool },
    /// The socket is down; the next attempt is in `retry_in`
    /// (`reconnecting` in the browser client).
    Reconnecting { attempt: u32, retry_in: Duration },
    /// The upgrade was refused with 401/403: the token is missing, wrong or
    /// revoked. Retries continue with backoff; set a new token on the
    /// `HttpClient` and call `reconnect_now`.
    AuthRejected { status: u16 },
    /// Replace the screen with `history` (`Terminal::replace_with_history`).
    Snapshot(Snapshot),
    /// Live bytes for `Terminal::feed`. Consecutive outputs for one
    /// terminal are merged; `seq` is the last merged sequence.
    Output {
        session: String,
        seq: u64,
        data: String,
    },
    Exit {
        session: String,
        seq: u64,
        exit_code: Option<i64>,
        signal: Option<i64>,
    },
    /// The PTY was replaced; reset the screen to `history`.
    Restarted {
        session: String,
        seq: u64,
        history: String,
    },
    /// A server `error`. Fatal session errors (`CLOSED`, `KILLED`,
    /// `IDLE_TIMEOUT`, `SESSION_NOT_FOUND`) also detach the terminal.
    Error(ErrorMessage),
    /// The connection was shut down; nothing follows.
    Closed,
}

/// Thread-safe FIFO of [`TerminalEvent`]s.
#[derive(Default)]
pub struct TerminalInbox {
    queue: Mutex<VecDeque<TerminalEvent>>,
    waker: Mutex<Option<Waker>>,
}

impl std::fmt::Debug for TerminalInbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalInbox")
            .field("len", &self.len())
            .finish()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl TerminalInbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_waker(&self, waker: Waker) {
        *lock(&self.waker) = Some(waker);
    }

    pub fn len(&self) -> usize {
        lock(&self.queue).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Queue an event, merging live output into a pending output for the
    /// same terminal.
    pub fn push(&self, event: TerminalEvent) {
        let was_empty = {
            let mut queue = lock(&self.queue);
            let was_empty = queue.is_empty();
            if let TerminalEvent::Output { session, seq, data } = &event
                && let Some(TerminalEvent::Output {
                    session: last_session,
                    seq: last_seq,
                    data: last_data,
                }) = queue.back_mut()
                && last_session == session
                && last_data.len() + data.len() <= MAX_MERGED_OUTPUT
            {
                last_data.push_str(data);
                *last_seq = *seq;
                return;
            }
            queue.push_back(event);
            was_empty
        };
        if was_empty && let Some(waker) = lock(&self.waker).as_ref() {
            waker();
        }
    }

    /// Pop up to `max` events or until `budget` has elapsed, calling
    /// `apply` for each. Returns how many remain; if non-zero, request
    /// another frame (the waker fires only on empty → non-empty).
    pub fn drain_with(
        &self,
        max: usize,
        budget: Duration,
        mut apply: impl FnMut(TerminalEvent),
    ) -> usize {
        let start = Instant::now();
        for _ in 0..max {
            let Some(event) = lock(&self.queue).pop_front() else {
                return 0;
            };
            apply(event);
            if start.elapsed() >= budget {
                break;
            }
        }
        self.len()
    }

    /// Take everything queued.
    pub fn drain_all(&self) -> Vec<TerminalEvent> {
        lock(&self.queue).drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn output(session: &str, seq: u64, data: &str) -> TerminalEvent {
        TerminalEvent::Output {
            session: session.into(),
            seq,
            data: data.into(),
        }
    }

    #[test]
    fn merges_output_and_wakes_once() {
        let inbox = TerminalInbox::new();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        inbox.set_waker(Box::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }));
        inbox.push(output("a", 1, "x"));
        inbox.push(output("a", 2, "y"));
        inbox.push(output("b", 3, "z"));
        inbox.push(output("a", 4, "w"));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert_eq!(
            inbox.drain_all(),
            vec![
                output("a", 2, "xy"),
                output("b", 3, "z"),
                output("a", 4, "w")
            ]
        );
        inbox.push(TerminalEvent::Closed);
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn drain_respects_max() {
        let inbox = TerminalInbox::new();
        for i in 0..5 {
            inbox.push(TerminalEvent::Connected { reconnect: i > 0 });
        }
        let mut seen = 0;
        let left = inbox.drain_with(3, Duration::from_secs(1), |_| seen += 1);
        assert_eq!((seen, left), (3, 2));
    }
}
