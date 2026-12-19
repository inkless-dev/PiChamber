//! `--frame-log <path>`: one JSONL line per rendered frame, for `tools/bench`.
//!
//! Each line is `{"t_ms", "dt_ms", "render_us", "drained", "remaining"}`:
//! - `t_ms`: ms since the log was opened (monotonic);
//! - `dt_ms`: ms since the previous frame's render began;
//! - `render_us`: time inside `Shell::render` (element construction and the inbox drain, not
//!   GPUI layout, paint or present, which run after it returns);
//! - `drained`: inbox items applied this frame, or `null` (`Live::drain` doesn't report it yet);
//! - `remaining`: items still queued after the drain, or `null` without a server.
//!
//! Without the flag `begin` returns an inert guard: one thread-local read per frame. With it,
//! lines go to a buffer that a helper thread flushes 250 ms after the first unflushed write.
//! The helper blocks on a condvar while nothing is pending, so an idle app gets no wakeups.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const FLUSH_AFTER: Duration = Duration::from_millis(250);

struct Shared {
    out: Mutex<(BufWriter<File>, bool)>,
    dirty: Condvar,
}

struct Log {
    shared: Arc<Shared>,
    start: Instant,
    last: Cell<Option<Instant>>,
    drained: Cell<Option<usize>>,
    remaining: Cell<Option<usize>>,
}

thread_local! {
    static LOG: RefCell<Option<Log>> = const { RefCell::new(None) };
}

/// Open the log on the UI thread (the thread that renders `Shell`).
pub fn init(path: &str) -> std::io::Result<()> {
    let shared = Arc::new(Shared {
        out: Mutex::new((BufWriter::new(File::create(path)?), false)),
        dirty: Condvar::new(),
    });
    let flusher = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("frame-log".into())
        .spawn(move || flush_loop(&flusher))?;
    LOG.with(|log| {
        *log.borrow_mut() = Some(Log {
            shared,
            start: Instant::now(),
            last: Cell::new(None),
            drained: Cell::new(None),
            remaining: Cell::new(None),
        });
    });
    Ok(())
}

fn flush_loop(shared: &Shared) {
    let Ok(mut guard) = shared.out.lock() else {
        return;
    };
    loop {
        while !guard.1 {
            guard = match shared.dirty.wait(guard) {
                Ok(g) => g,
                Err(_) => return,
            };
        }
        // Coalesce: let a burst of frames accumulate before writing.
        guard = match shared.dirty.wait_timeout(guard, FLUSH_AFTER) {
            Ok((g, _)) => g,
            Err(_) => return,
        };
        let _ = guard.0.flush();
        guard.1 = false;
    }
}

/// Measures one `render`; the line is written when it drops.
pub struct Frame(Option<Instant>);

/// Call first thing in `Render::render`; keep the guard alive to the end of it.
pub fn begin() -> Frame {
    Frame(LOG.with(|log| log.borrow().is_some()).then(Instant::now))
}

/// Report this frame's inbox drain (`drained` may be unknown).
pub fn drain(drained: Option<usize>, remaining: usize) {
    LOG.with(|log| {
        if let Some(log) = log.borrow().as_ref() {
            log.drained.set(drained);
            log.remaining.set(Some(remaining));
        }
    });
}

fn json_num(v: Option<usize>) -> String {
    v.map_or_else(|| "null".to_string(), |n| n.to_string())
}

impl Drop for Frame {
    fn drop(&mut self) {
        let Some(begun) = self.0 else {
            return;
        };
        let render_us = begun.elapsed().as_micros();
        LOG.with(|log| {
            let Some(log) = log.borrow().as_ref().map(|l| {
                (
                    Arc::clone(&l.shared),
                    l.start,
                    l.last.replace(Some(begun)),
                    l.drained.take(),
                    l.remaining.take(),
                )
            }) else {
                return;
            };
            let (shared, start, last, drained, remaining) = log;
            let t_ms = begun.duration_since(start).as_secs_f64() * 1e3;
            let dt_ms = last.map_or(0.0, |l| begun.duration_since(l).as_secs_f64() * 1e3);
            let line = format!(
                "{{\"t_ms\":{t_ms:.3},\"dt_ms\":{dt_ms:.3},\"render_us\":{render_us},\"drained\":{},\"remaining\":{}}}\n",
                json_num(drained),
                json_num(remaining),
            );
            if let Ok(mut out) = shared.out.lock() {
                let _ = out.0.write_all(line.as_bytes());
                if !out.1 {
                    out.1 = true;
                    shared.dirty.notify_one();
                }
            }
        });
    }
}
