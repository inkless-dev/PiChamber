use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::name::validate_name;
use crate::store::{Store, WriteError, WriteOutcome};

/// Why [`Writer::flush`] did not confirm a write.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlushError {
    #[error("timed out waiting for the document to be written")]
    Timeout,
    /// The latest write failed; the message is also in [`DocStatus::last_error`].
    #[error("write failed: {0}")]
    Failed(String),
}

/// What the UI can read about one document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocStatus {
    /// A save is queued or being written.
    pub pending: bool,
    /// Error of the most recent write attempt; cleared by the next success.
    pub last_error: Option<String>,
    /// Revision most recently applied to disk.
    pub written_revision: Option<u64>,
}

#[derive(Default)]
struct State {
    pending: HashMap<String, (u64, Value)>,
    in_flight: HashSet<String>,
    status: HashMap<String, DocStatus>,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    done: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Background writer: one thread, per-document coalescing, latest wins.
/// Dropping it writes everything still pending.
pub struct Writer {
    store: Store,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn new(store: Store) -> Writer {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let thread = {
            let (store, shared) = (store.clone(), shared.clone());
            std::thread::Builder::new()
                .name("pc-store-writer".into())
                .spawn(move || run(&store, &shared))
                .expect("spawn pc-store writer thread")
        };
        Writer {
            store,
            shared,
            thread: Some(thread),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Queue `value` and return immediately. Replaces any queued save of the same
    /// document with an equal or older revision; a save older than the queued one
    /// is dropped (returns `false`). Invalid names return an error.
    pub fn save(&self, name: &str, revision: u64, value: Value) -> Result<bool, WriteError> {
        validate_name(name)?;
        let mut st = self.shared.lock();
        if st.pending.get(name).is_some_and(|(r, _)| *r > revision) {
            return Ok(false);
        }
        st.pending.insert(name.to_string(), (revision, value));
        st.status.entry(name.to_string()).or_default().pending = true;
        self.shared.work.notify_one();
        Ok(true)
    }

    /// Block until everything saved for `name` so far is on disk (or dropped as
    /// stale), up to `timeout`. Returns the last write error if it failed.
    pub fn flush(&self, name: &str, timeout: Duration) -> Result<(), FlushError> {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.lock();
        while st.pending.contains_key(name) || st.in_flight.contains(name) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(FlushError::Timeout);
            }
            st = self
                .shared
                .done
                .wait_timeout(st, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        match st.status.get(name).and_then(|s| s.last_error.clone()) {
            Some(e) => Err(FlushError::Failed(e)),
            None => Ok(()),
        }
    }

    /// [`flush`](Self::flush) every document; shares one deadline. Returns the
    /// first failure.
    pub fn flush_all(&self, timeout: Duration) -> Result<(), FlushError> {
        let deadline = Instant::now() + timeout;
        let names: Vec<String> = self.shared.lock().status.keys().cloned().collect();
        let mut first = Ok(());
        for name in names {
            let left = deadline.saturating_duration_since(Instant::now());
            if let Err(e) = self.flush(&name, left) {
                first = first.and(Err(e));
            }
        }
        first
    }

    /// Current status of a document (default if never saved).
    pub fn status(&self, name: &str) -> DocStatus {
        self.shared
            .lock()
            .status
            .get(name)
            .cloned()
            .unwrap_or_default()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.work.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(store: &Store, shared: &Shared) {
    loop {
        let batch: Vec<(String, u64, Value)> = {
            let mut st = shared.lock();
            while st.pending.is_empty() && !st.shutdown {
                st = shared.work.wait(st).unwrap_or_else(|p| p.into_inner());
            }
            if st.pending.is_empty() {
                return;
            }
            let batch: Vec<_> = st.pending.drain().map(|(n, (r, v))| (n, r, v)).collect();
            for (n, ..) in &batch {
                st.in_flight.insert(n.clone());
            }
            batch
        };
        for (name, revision, value) in batch {
            let result = store.write(&name, revision, &value);
            let mut st = shared.lock();
            st.in_flight.remove(&name);
            let queued_again = st.pending.contains_key(&name);
            let status = st.status.entry(name.clone()).or_default();
            status.pending = queued_again;
            match result {
                Ok(WriteOutcome::Written) => {
                    status.last_error = None;
                    status.written_revision = Some(revision);
                }
                Ok(WriteOutcome::Stale) => {}
                Err(e) => {
                    log::warn!("pc-store: {e}");
                    status.last_error = Some(e.to_string());
                }
            }
            drop(st);
            shared.done.notify_all();
        }
    }
}
