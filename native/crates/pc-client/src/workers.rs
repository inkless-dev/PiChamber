//! A small fixed pool of worker threads for blocking HTTP calls.
//!
//! Results never touch UI state directly: the `done` callback runs on the
//! worker thread and normally pushes a reply into the [`crate::Inbox`],
//! which the UI drains within its frame budget (`PLAN.md` §5a rule 4).

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::inbox::Inbox;

type Job = Box<dyn FnOnce() + Send + 'static>;

/// The worker pool. Dropping it lets queued jobs finish, then joins.
pub struct Workers {
    sender: Option<Sender<Job>>,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Workers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workers")
            .field("threads", &self.threads.len())
            .finish()
    }
}

impl Workers {
    /// `count` threads (at least one), named `pc-http-<n>`.
    pub fn new(count: usize) -> Self {
        let (sender, receiver) = channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let threads = (0..count.max(1))
            .map(|n| {
                let receiver = Arc::clone(&receiver);
                std::thread::Builder::new()
                    .name(format!("pc-http-{n}"))
                    .spawn(move || worker_loop(&receiver))
                    .expect("spawn http worker")
            })
            .collect();
        Self {
            sender: Some(sender),
            threads,
        }
    }

    /// Run `job` on a worker.
    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        if let Some(sender) = &self.sender {
            // Only fails after shutdown, when the job is dropped on purpose.
            let _ = sender.send(Box::new(job));
        }
    }

    /// Run `work` on a worker and hand its result to `done` there.
    pub fn run<T: 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(T) + Send + 'static,
    ) {
        self.spawn(move || done(work()));
    }

    /// Run `work` and push `map(result)` into `inbox` as a reply.
    pub fn run_into<T: 'static, R: Send + 'static>(
        &self,
        inbox: &Arc<Inbox<R>>,
        work: impl FnOnce() -> T + Send + 'static,
        map: impl FnOnce(T) -> R + Send + 'static,
    ) {
        let inbox = Arc::clone(inbox);
        self.spawn(move || inbox.push_reply(map(work())));
    }
}

fn worker_loop(receiver: &Mutex<Receiver<Job>>) {
    loop {
        let job = {
            let guard = receiver
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.recv()
        };
        match job {
            Ok(job) => {
                // A panicking job must not take the worker down with it.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    log::error!("pc-client: an HTTP worker job panicked");
                }
            }
            Err(_) => return,
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.sender.take();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_arrive_in_inbox() {
        let inbox = Arc::new(Inbox::<u32>::new());
        let workers = Workers::new(2);
        for n in 0..4 {
            workers.run_into(&inbox, move || n * 2, |v| v + 1);
        }
        workers.spawn(|| panic!("isolated"));
        drop(workers);
        let mut replies: Vec<u32> = inbox
            .drain(16, std::time::Duration::from_secs(1))
            .items
            .into_iter()
            .filter_map(|item| match item {
                crate::inbox::Item::Reply(r) => Some(r),
                _ => None,
            })
            .collect();
        replies.sort();
        assert_eq!(replies, vec![1, 3, 5, 7]);
    }
}
