//! The `/api/pi/events` stream for one server: a supervisor thread that
//! runs [`ConnMachine`], and one reader thread per connection attempt.
//!
//! - The reader frames bytes ([`SseFramer`]), decodes each data line with
//!   `pc_protocol::parse_line` (borrowed fast path for deltas) and pushes
//!   owned events straight into the [`Inbox`].
//! - The supervisor turns timers into [`Input::Tick`] (via
//!   `recv_timeout`), applies effects, and wakes at least every
//!   [`WAKE_CHECK`] so a wall-clock jump (sleep) is noticed.
//! - An aborted reader cannot be interrupted inside a blocking read; it
//!   stops pushing at once (generation check) and exits at its next read,
//!   which the 15 s heartbeat or the per-read timeout bounds.
//! - The resume position comes from the caller ([`CursorSource`]) on every
//!   connect; `pc-sync` owns cursors.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pc_protocol::{STREAM_EPOCH_CAPABILITY, StreamItem, parse_line};

use crate::conn::{Clock, ConnMachine, Effect, Failure, Input, Timings};
use crate::framer::SseFramer;
use crate::http::{HttpClient, build_agent, retry_after_header};
use crate::inbox::{Inbox, Item, ResyncReason, ServerId};

/// The supervisor never sleeps longer than this (wake-from-sleep check).
pub const WAKE_CHECK: Duration = Duration::from_secs(5);
const READ_BUFFER: usize = 16 * 1024;

/// Where a (re)connect resumes. `from_sequence` is sent only together with
/// `stream_epoch` (the server refuses a cursor it cannot epoch-verify).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResumePoint {
    pub from_sequence: Option<u64>,
    pub stream_epoch: Option<String>,
    /// Opaque project-daemon cursor (newest `cursor` the owner accepted).
    pub cursor: Option<String>,
}

/// Supplies the resume position at each connect.
pub trait CursorSource: Send + Sync + 'static {
    fn resume_point(&self) -> ResumePoint;
}

impl<F: Fn() -> ResumePoint + Send + Sync + 'static> CursorSource for F {
    fn resume_point(&self) -> ResumePoint {
        self()
    }
}

/// Stream options.
#[derive(Debug, Clone, Default)]
pub struct StreamConfig {
    pub server: Option<ServerId>,
    /// Filter to one session (`?sessionId=`); normally `None`.
    pub session_id: Option<String>,
    /// Filter to one project directory (`?directory=`); normally `None`.
    pub directory: Option<String>,
    pub timings: Option<Timings>,
}

/// The query string for a connect (`resolveStreamQuery` in transport.ts).
pub fn stream_query(resume: &ResumePoint, config: &StreamConfig) -> Vec<(String, String)> {
    let mut query = Vec::new();
    let epoch = resume.stream_epoch.as_deref().filter(|e| !e.is_empty());
    if let (Some(sequence), Some(_)) = (resume.from_sequence, epoch) {
        query.push(("fromSequence".to_owned(), sequence.to_string()));
    }
    if let Some(session) = config.session_id.as_deref().filter(|s| !s.is_empty()) {
        query.push(("sessionId".to_owned(), session.to_owned()));
    }
    if let Some(directory) = config.directory.as_deref().filter(|d| !d.is_empty()) {
        query.push(("directory".to_owned(), directory.to_owned()));
    }
    if let Some(epoch) = epoch {
        query.push(("streamEpoch".to_owned(), epoch.to_owned()));
    }
    if let Some(cursor) = resume.cursor.as_deref().filter(|c| !c.is_empty()) {
        query.push(("cursor".to_owned(), cursor.to_owned()));
    }
    query.push((
        "capabilities".to_owned(),
        STREAM_EPOCH_CAPABILITY.to_owned(),
    ));
    query
}

struct Shared {
    /// Generation readers may push for (0: none).
    current: AtomicU64,
    /// Set by readers on every read; cleared by the supervisor.
    bytes: AtomicBool,
}

/// A running event stream. Dropping it stops the stream.
pub struct EventStream {
    tx: Sender<Input>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for EventStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventStream").finish_non_exhaustive()
    }
}

impl EventStream {
    /// Start streaming `http`'s server into `inbox`.
    pub fn start<R: Send + 'static>(
        http: HttpClient,
        inbox: Arc<Inbox<R>>,
        cursor: Arc<dyn CursorSource>,
        config: StreamConfig,
    ) -> Self {
        let (tx, rx) = channel();
        let reader_tx = tx.clone();
        let thread = std::thread::Builder::new()
            .name("pc-sse-supervisor".into())
            .spawn(move || supervise(http, inbox, cursor, config, rx, reader_tx))
            .expect("spawn sse supervisor");
        Self {
            tx,
            thread: Some(thread),
        }
    }

    /// Reconnect now, skipping any backoff (after sign-in, a token change
    /// or a network change). No effect while connected.
    pub fn reconnect_now(&self) {
        let _ = self.tx.send(Input::ReconnectNow);
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let _ = self.tx.send(Input::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Clocks {
    origin: Instant,
}

impl Clocks {
    fn now(&self) -> Clock {
        Clock {
            mono: self.origin.elapsed().as_millis() as u64,
            wall: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        }
    }
}

fn supervise<R: Send + 'static>(
    http: HttpClient,
    inbox: Arc<Inbox<R>>,
    cursor: Arc<dyn CursorSource>,
    config: StreamConfig,
    rx: Receiver<Input>,
    reader_tx: Sender<Input>,
) {
    let server = config.server.unwrap_or(ServerId(0));
    let timings = config.timings.clone().unwrap_or_default();
    let read_timeout = Duration::from_millis(timings.heartbeat + timings.stale_grace);
    let connect_timeout = Duration::from_millis(timings.connect_timeout);
    let agent = build_agent(connect_timeout);
    let mut machine = ConnMachine::new(http.is_loopback(), timings);
    let clocks = Clocks {
        origin: Instant::now(),
    };
    machine.seed_jitter(clocks.now().wall);
    let shared = Arc::new(Shared {
        current: AtomicU64::new(0),
        bytes: AtomicBool::new(false),
    });
    let mut input = Input::Start;
    loop {
        let stopping = matches!(input, Input::Stop);
        let mut effects = Vec::new();
        if shared.bytes.swap(false, Ordering::AcqRel) && !stopping {
            let generation = machine.generation();
            effects.extend(machine.step(clocks.now(), Input::Bytes { generation }));
        }
        effects.extend(machine.step(clocks.now(), input));
        for effect in effects {
            match effect {
                Effect::Connect {
                    generation,
                    reconnect,
                } => {
                    shared.current.store(generation, Ordering::Release);
                    let reader = Reader {
                        server,
                        generation,
                        reconnect,
                        url: http.url_owned(
                            "/api/pi/events",
                            &stream_query(&cursor.resume_point(), &config),
                        ),
                        token: http.token(),
                        headers: http.extra_headers().clone(),
                        agent: agent.clone(),
                        connect_timeout,
                        read_timeout,
                        inbox: Arc::clone(&inbox),
                        tx: reader_tx.clone(),
                        shared: Arc::clone(&shared),
                    };
                    let spawned = std::thread::Builder::new()
                        .name(format!("pc-sse-{}", server.0))
                        .spawn(move || reader.run());
                    if spawned.is_err() {
                        let _ = reader_tx.send(Input::Failed {
                            generation,
                            failure: Failure::Network,
                        });
                    }
                }
                Effect::Abort { generation } => {
                    let _ = shared.current.compare_exchange(
                        generation,
                        0,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                Effect::Status(status) => inbox.push_item(Item::Link { server, status }),
                Effect::Resync(reason) => {
                    if reason == ResyncReason::Wake {
                        inbox.discard_events(server);
                    }
                    inbox.push_item(Item::Resync { server, reason });
                }
            }
        }
        if stopping {
            return;
        }
        let now = clocks.now().mono;
        let wait = machine
            .next_deadline()
            .map(|deadline| Duration::from_millis(deadline.saturating_sub(now)))
            .unwrap_or(WAKE_CHECK)
            .min(WAKE_CHECK);
        input = match rx.recv_timeout(wait) {
            Ok(input) => input,
            Err(RecvTimeoutError::Timeout) => Input::Tick,
            Err(RecvTimeoutError::Disconnected) => Input::Stop,
        };
    }
}

struct Reader<R> {
    server: ServerId,
    generation: u64,
    reconnect: bool,
    url: String,
    token: Option<crate::Secret>,
    headers: std::collections::BTreeMap<String, String>,
    agent: ureq::Agent,
    connect_timeout: Duration,
    read_timeout: Duration,
    inbox: Arc<Inbox<R>>,
    tx: Sender<Input>,
    shared: Arc<Shared>,
}

impl<R> Reader<R> {
    fn live(&self) -> bool {
        self.shared.current.load(Ordering::Acquire) == self.generation
    }

    fn fail(&self, failure: Failure) {
        let _ = self.tx.send(Input::Failed {
            generation: self.generation,
            failure,
        });
    }

    fn run(self) {
        let mut request = self
            .agent
            .get(&self.url)
            .config()
            .timeout_recv_response(Some(self.connect_timeout))
            .timeout_per_read(Some(self.read_timeout))
            .build()
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache");
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(token) = &self.token {
            request = request.header("Authorization", format!("Bearer {}", token.expose()));
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(error) => {
                log::debug!(
                    "pc-client: event stream connect failed: {}",
                    short(&error.to_string())
                );
                return self.fail(Failure::Network);
            }
        };
        let status = response.status().as_u16();
        if status != 200 {
            let retry_after = retry_after_header(response.headers());
            log::debug!("pc-client: event stream answered {status}");
            return self.fail(Failure::Status {
                status,
                retry_after,
            });
        }
        if !self.live() {
            return;
        }
        let _ = self.tx.send(Input::Opened {
            generation: self.generation,
        });
        self.inbox.push_item(Item::Opened {
            server: self.server,
            reconnect: self.reconnect,
        });
        let mut body = response.into_body().into_reader();
        let mut framer = SseFramer::new();
        let mut buffer = vec![0u8; READ_BUFFER];
        loop {
            let read = body.read(&mut buffer);
            if !self.live() {
                return;
            }
            let n = match read {
                Ok(0) => return self.fail(Failure::Network),
                Ok(n) => n,
                Err(error) => {
                    log::debug!("pc-client: event stream read failed: {}", error.kind());
                    return self.fail(Failure::Network);
                }
            };
            self.shared.bytes.store(true, Ordering::Release);
            let framed = framer.push(&buffer[..n], |frame| {
                if frame.is_heartbeat() || frame.data.trim().is_empty() {
                    return;
                }
                match parse_line(frame.data.trim()) {
                    Ok(StreamItem::Delta(delta)) => self.inbox.push_delta(self.server, &delta),
                    Ok(StreamItem::Event(event)) => self.inbox.push_event(self.server, event),
                    Err(error) => {
                        // Never log the frame itself: it may hold user text.
                        log::warn!(
                            "pc-client: skipped an undecodable event frame ({})",
                            error.classify_name()
                        );
                        self.inbox.push_item(Item::Resync {
                            server: self.server,
                            reason: ResyncReason::Malformed,
                        });
                    }
                }
            });
            if framed.is_err() {
                return self.fail(Failure::Network);
            }
        }
    }
}

trait ClassifyName {
    fn classify_name(&self) -> &'static str;
}

impl ClassifyName for serde_json::Error {
    fn classify_name(&self) -> &'static str {
        match self.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        }
    }
}

/// Error text without any URL query (which may carry a cursor).
fn short(text: &str) -> String {
    text.split('?')
        .next()
        .unwrap_or(text)
        .chars()
        .take(120)
        .collect()
}

impl HttpClient {
    pub(crate) fn url_owned(&self, path: &str, query: &[(String, String)]) -> String {
        let pairs: Vec<(&str, &str)> = query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.url(path, &pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_matches_transport_ts() {
        let config = StreamConfig::default();
        let q = stream_query(&ResumePoint::default(), &config);
        assert_eq!(
            q,
            vec![("capabilities".into(), "events.streamEpoch".into())]
        );
        // A sequence without an epoch is never sent.
        let q = stream_query(
            &ResumePoint {
                from_sequence: Some(4),
                ..Default::default()
            },
            &config,
        );
        assert_eq!(q.len(), 1);
        let q = stream_query(
            &ResumePoint {
                from_sequence: Some(4),
                stream_epoch: Some("e1".into()),
                cursor: Some("c".into()),
            },
            &StreamConfig {
                session_id: Some("s".into()),
                ..Default::default()
            },
        );
        let keys: Vec<&str> = q.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "fromSequence",
                "sessionId",
                "streamEpoch",
                "cursor",
                "capabilities"
            ]
        );
    }
}
