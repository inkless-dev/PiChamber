//! One `/api/terminal/ws` socket shared by every terminal tab of a server,
//! like `TerminalTransport` in `packages/ui/src/lib/terminalApi.ts`.
//!
//! ## Auth (what the native client must do)
//!
//! The upgrade is authenticated by `uiAuthController.ensureSessionToken`,
//! which accepts, in order: a UI session cookie, the **local CLI token** as
//! an `Authorization: Bearer` header (direct loopback only), a URL token
//! (`?oc_url_token=`, minted by `POST /auth/url-token`, 60 s, establishment
//! only), or an `oc_client_…` bearer header. Browsers cannot set headers,
//! hence URL tokens; we can, so by default [`WsAuth::BearerHeader`] sends the
//! `HttpClient`'s token as a header. That is also the only way the local CLI
//! token works: a URL token minted with it is refused at open
//! (`isPrincipalValidForEstablishment` rejects the CLI principal).
//! [`WsAuth::UrlToken`] mints a fresh URL token before every attempt, for
//! paths that strip headers (proxies); never use it with the CLI token.
//!
//! When UI auth is on the server also requires an `Origin` that matches its
//! own origin (`isRequestOriginAllowed`); with it off, a foreign `Origin` is
//! refused (`isCrossSiteRequest`). So we always send the server's own origin
//! (derived from the base URL), which passes both.
//!
//! ## Behaviour (mirrors `terminalApi.ts`)
//!
//! - On open: `hello`, then `attach` for every attached terminal; each
//!   answers with an authoritative `snapshot` (history + sequence).
//! - Events with `q <=` the last seen sequence for that terminal are dropped.
//! - Keepalive: `ping` every 45 s, 10 s pong deadline; any inbound message
//!   clears the deadline; a miss drops the socket and reconnects.
//!   [`TerminalConnection::probe`] sends one immediately (on resume).
//! - Reconnect backoff `min(500 ms · 2^(n-1), 8 s)` while anything is
//!   attached; [`TerminalConnection::reconnect_now`] skips the wait.
//! - With nothing attached the socket stays open 15 s for reuse
//!   (`IDLE_SOCKET_GRACE_MS`), then closes.
//! - Writes made while disconnected are queued (bounded) and sent after the
//!   re-attach; writes are split under the server's 64 KiB frame cap.
//!
//! ## Threading
//!
//! One thread per connection owns the socket (non-blocking, `mio`); the
//! handle sends commands over a channel and wakes it with a `mio::Waker`.
//! Idle cost: none while disconnected with nothing attached, one wake per
//! 45 s keepalive while connected.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mio::net::TcpStream;
use mio::{Events, Interest, Poll, Token};
use pc_client::HttpClient;
use pc_client::http::encode_component;
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use tungstenite::http::HeaderValue;
use tungstenite::protocol::{WebSocket, WebSocketConfig};

use crate::inbox::{TerminalEvent, TerminalInbox};
use crate::protocol::{self, Message, TERMINAL_WS_PATH};

/// `TERMINAL_KEEPALIVE_INTERVAL_MS`.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(45);
/// `TERMINAL_PONG_TIMEOUT_MS`.
pub const PONG_TIMEOUT: Duration = Duration::from_secs(10);
/// Connect + TLS + upgrade deadline (the browser's 10 s open timeout).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// `IDLE_SOCKET_GRACE_MS`.
pub const IDLE_SOCKET_GRACE: Duration = Duration::from_secs(15);
/// Input queued while disconnected, at most (oldest dropped beyond).
pub const MAX_PENDING_WRITE_BYTES: usize = 256 * 1024;

const SOCKET: Token = Token(0);
const WAKER: Token = Token(1);

/// `min(500 · 2^min(n-1, 10), 8000)` ms.
pub fn backoff(failures: u32) -> Duration {
    let exp = failures.saturating_sub(1).min(10);
    Duration::from_millis((500u64 << exp).min(8_000))
}

/// How the upgrade request authenticates (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WsAuth {
    /// `Authorization: Bearer <HttpClient token>` (nothing when no token).
    #[default]
    BearerHeader,
    /// `?oc_url_token=` minted via `POST /auth/url-token` before each attempt.
    UrlToken,
}

/// Connection settings.
#[derive(Debug, Clone)]
pub struct ConnectionConfig {
    /// Base URL and bearer token (read at every attempt, so `set_token`
    /// takes effect on the next reconnect).
    pub http: HttpClient,
    pub auth: WsAuth,
    /// `Origin` header; `None` derives the server's own origin from the
    /// base URL.
    pub origin: Option<String>,
}

impl ConnectionConfig {
    pub fn new(http: HttpClient) -> Self {
        Self {
            http,
            auth: WsAuth::default(),
            origin: None,
        }
    }
}

/// Parts of the base URL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    tls: bool,
    host: String,
    port: u16,
    /// `host` or `host:port` as written (for `Host`/`Origin`).
    authority: String,
    /// Path prefix of the base URL, without a trailing slash.
    prefix: String,
}

fn parse_base(base: &str) -> io::Result<Target> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "unsupported server URL");
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => false,
        "https" | "wss" => true,
        _ => return Err(invalid()),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    if authority.is_empty() {
        return Err(invalid());
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let (host, after) = stripped.split_once(']').ok_or_else(invalid)?;
        (host, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    let port = match port {
        Some(p) => p.parse().map_err(|_| invalid())?,
        None if tls => 443,
        None => 80,
    };
    Ok(Target {
        tls,
        host: host.to_owned(),
        port,
        authority: authority.to_owned(),
        prefix: path.to_owned(),
    })
}

impl Target {
    fn ws_url(&self, url_token: Option<&str>) -> String {
        let scheme = if self.tls { "wss" } else { "ws" };
        let mut url = format!(
            "{scheme}://{}{}{TERMINAL_WS_PATH}",
            self.authority, self.prefix
        );
        if let Some(token) = url_token {
            url.push_str("?oc_url_token=");
            url.push_str(&encode_component(token));
        }
        url
    }

    fn origin(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}", self.authority)
    }
}

/// Plain TCP or rustls over the same non-blocking socket.
enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn tcp(&mut self) -> &mut TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &mut s.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

/// rustls with the ring provider and the OS verifier, as in
/// `pc_client::http::build_agent`.
#[allow(deprecated)]
fn tls_config() -> io::Result<Arc<rustls::ClientConfig>> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            use rustls_platform_verifier::BuilderVerifierExt;
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .and_then(|b| b.with_platform_verifier())
                .map(|b| Arc::new(b.with_no_client_auth()))
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(io::Error::other)
}

enum Command {
    Attach(String),
    Detach(String),
    Write(String, String),
    ReconnectNow,
    Probe,
}

/// Handle to the socket thread. Dropping it closes the socket.
pub struct TerminalConnection {
    commands: Sender<Command>,
    waker: Arc<mio::Waker>,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for TerminalConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalConnection").finish_non_exhaustive()
    }
}

impl TerminalConnection {
    /// Start the socket thread. It connects once something is attached.
    pub fn start(config: ConnectionConfig, inbox: Arc<TerminalInbox>) -> io::Result<Self> {
        let target = parse_base(config.http.base_url())?;
        let poll = Poll::new()?;
        let waker = Arc::new(mio::Waker::new(poll.registry(), WAKER)?);
        let (commands, rx) = channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let mut worker = Worker {
            config,
            target,
            poll,
            rx,
            inbox,
            shutdown: shutdown.clone(),
            attached: BTreeSet::new(),
            last_seq: HashMap::new(),
            pending: VecDeque::new(),
            pending_bytes: 0,
            link: None,
            failures: 0,
            retry_at: None,
            idle_close_at: None,
            ever_connected: false,
        };
        let thread = std::thread::Builder::new()
            .name("pc-terminal-ws".into())
            .spawn(move || worker.run())?;
        Ok(Self {
            commands,
            waker,
            shutdown,
            thread: Some(thread),
        })
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            let _ = self.waker.wake();
        }
    }

    /// Receive output for `session`; the server answers with a snapshot.
    /// Attaching again requests a fresh snapshot.
    pub fn attach(&self, session: &str) {
        self.send(Command::Attach(session.to_owned()));
    }

    /// Stop receiving output for `session` (the PTY keeps running).
    pub fn detach(&self, session: &str) {
        self.send(Command::Detach(session.to_owned()));
    }

    /// Send input (keys, paste, terminal replies). Empty input is ignored.
    pub fn write(&self, session: &str, data: &str) {
        if !data.is_empty() {
            self.send(Command::Write(session.to_owned(), data.to_owned()));
        }
    }

    /// Drop the current socket (if any) and connect now: after a token
    /// change, network change, or to skip a backoff wait.
    pub fn reconnect_now(&self) {
        self.send(Command::ReconnectNow);
    }

    /// Liveness probe (system resume, window shown, network back): ping now
    /// if connected, or retry now if waiting to reconnect.
    pub fn probe(&self) {
        self.send(Command::Probe);
    }

    /// Close the socket and stop the thread, waiting for it.
    pub fn close(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = self.waker.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for TerminalConnection {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Live {
    ws: WebSocket<Stream>,
    ping_at: Instant,
    pong_deadline: Option<Instant>,
}

struct Worker {
    config: ConnectionConfig,
    target: Target,
    poll: Poll,
    rx: Receiver<Command>,
    inbox: Arc<TerminalInbox>,
    shutdown: Arc<AtomicBool>,
    attached: BTreeSet<String>,
    last_seq: HashMap<String, u64>,
    pending: VecDeque<(String, String)>,
    pending_bytes: usize,
    link: Option<Live>,
    failures: u32,
    retry_at: Option<Instant>,
    idle_close_at: Option<Instant>,
    ever_connected: bool,
}

/// Why a connection attempt or a live socket failed.
enum Failure {
    Io(String),
    Http(u16),
    Shutdown,
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if e.kind() == io::ErrorKind::WouldBlock)
}

impl Worker {
    fn run(&mut self) {
        let mut events = Events::with_capacity(16);
        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
            self.drain_commands();
            let now = Instant::now();
            if self.link.is_none()
                && !self.attached.is_empty()
                && self.retry_at.is_none_or(|t| t <= now)
            {
                self.connect();
                continue;
            }
            self.pump();
            self.timers(Instant::now());
            let timeout = self
                .next_deadline()
                .map(|d| d.saturating_duration_since(Instant::now()));
            if let Err(e) = self.poll.poll(&mut events, timeout)
                && e.kind() != io::ErrorKind::Interrupted
            {
                log::warn!("terminal ws poll failed: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some(mut live) = self.link.take() {
            let _ = live.ws.close(None);
            let _ = live.ws.flush();
            let _ = self.poll.registry().deregister(live.ws.get_mut().tcp());
        }
        self.inbox.push(TerminalEvent::Closed);
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut deadline: Option<Instant> = None;
        let mut consider = |t: Option<Instant>| {
            if let Some(t) = t {
                deadline = Some(deadline.map_or(t, |d| d.min(t)));
            }
        };
        if let Some(live) = &self.link {
            consider(Some(live.ping_at));
            consider(live.pong_deadline);
            consider(self.idle_close_at);
        } else if !self.attached.is_empty() {
            consider(self.retry_at);
        }
        deadline
    }

    fn drain_commands(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(command) => self.command(command),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.shutdown.store(true, Ordering::SeqCst);
                    return;
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Attach(session) => {
                self.idle_close_at = None;
                self.attached.insert(session.clone());
                self.last_seq.remove(&session);
                self.send(&Message::Attach { session });
            }
            Command::Detach(session) => {
                self.attached.remove(&session);
                self.last_seq.remove(&session);
                self.pending.retain(|(s, _)| *s != session);
                self.pending_bytes = self.pending.iter().map(|(_, d)| d.len()).sum();
                self.send(&Message::Detach { session });
                if self.attached.is_empty() {
                    self.failures = 0;
                    self.retry_at = None;
                    if self.link.is_some() {
                        self.idle_close_at = Some(Instant::now() + IDLE_SOCKET_GRACE);
                    }
                }
            }
            Command::Write(session, data) => {
                if self.link.is_some() {
                    self.send_write(&session, &data);
                } else {
                    self.pending_bytes += data.len();
                    self.pending.push_back((session, data));
                    while self.pending_bytes > MAX_PENDING_WRITE_BYTES {
                        let Some((_, dropped)) = self.pending.pop_front() else {
                            break;
                        };
                        self.pending_bytes -= dropped.len();
                        log::warn!("terminal input dropped while disconnected");
                    }
                }
            }
            Command::ReconnectNow => {
                self.failures = 0;
                self.retry_at = None;
                if self.link.is_some() && !self.attached.is_empty() {
                    self.drop_link();
                }
            }
            Command::Probe => {
                if let Some(live) = &mut self.link {
                    if live.pong_deadline.is_none() {
                        live.ping_at = Instant::now();
                    }
                } else {
                    self.retry_at = None;
                }
            }
        }
    }

    fn send(&mut self, message: &Message) {
        let frame = protocol::encode(message);
        self.send_frame(frame);
    }

    fn send_write(&mut self, session: &str, data: &str) {
        for frame in protocol::encode_write(session, data) {
            self.send_frame(frame);
        }
    }

    fn send_frame(&mut self, frame: Vec<u8>) {
        let Some(live) = &mut self.link else { return };
        match live.ws.write(tungstenite::Message::Binary(frame.into())) {
            Ok(()) => {}
            Err(e) if would_block(&e) => {}
            Err(e) => self.fail(Failure::Io(e.to_string())),
        }
    }

    /// Read everything available and flush queued writes.
    fn pump(&mut self) {
        loop {
            let Some(live) = &mut self.link else { return };
            match live.ws.read() {
                Ok(message) => {
                    live.pong_deadline = None;
                    self.incoming(message);
                }
                Err(e) if would_block(&e) => break,
                Err(e) => {
                    self.fail(Failure::Io(e.to_string()));
                    return;
                }
            }
        }
        if let Some(live) = &mut self.link {
            match live.ws.flush() {
                Ok(()) => {}
                Err(e) if would_block(&e) => {}
                Err(e) => self.fail(Failure::Io(e.to_string())),
            }
        }
    }

    fn timers(&mut self, now: Instant) {
        let Some(live) = &mut self.link else { return };
        if live.pong_deadline.is_some_and(|d| d <= now) {
            self.fail(Failure::Io("terminal keepalive timeout".into()));
            return;
        }
        if self.idle_close_at.is_some_and(|d| d <= now) {
            self.idle_close_at = None;
            if self.attached.is_empty() {
                self.drop_link();
                return;
            }
        }
        if live.ping_at <= now {
            live.ping_at = now + KEEPALIVE_INTERVAL;
            if live.pong_deadline.is_none() {
                live.pong_deadline = Some(now + PONG_TIMEOUT);
                self.send(&Message::Ping);
                self.pump();
            }
        }
    }

    fn incoming(&mut self, message: tungstenite::Message) {
        let bytes = match message {
            tungstenite::Message::Binary(b) => b,
            tungstenite::Message::Text(t) => {
                // The browser accepts untagged text JSON; do the same.
                let mut v = vec![protocol::CONTROL_TAG_JSON];
                v.extend_from_slice(t.as_bytes());
                v.into()
            }
            _ => return,
        };
        let message = match protocol::decode(&bytes) {
            Ok(m) => m,
            Err(e) => {
                log::debug!("terminal ws: ignoring frame: {e}");
                return;
            }
        };
        match message {
            Message::Hello | Message::Pong | Message::Ping => {}
            Message::Error(error) => {
                if error.fatal
                    && let Some(session) = &error.session
                {
                    self.attached.remove(session);
                    self.last_seq.remove(session);
                }
                self.inbox.push(TerminalEvent::Error(error));
            }
            Message::Snapshot(snapshot) => {
                if !self.attached.contains(&snapshot.session) {
                    return;
                }
                self.last_seq.insert(snapshot.session.clone(), snapshot.seq);
                self.inbox.push(TerminalEvent::Snapshot(snapshot));
            }
            Message::Output { .. } | Message::Exit { .. } | Message::Restarted { .. } => {
                let (Some(session), Some(seq)) = (message.session(), message.seq()) else {
                    return;
                };
                if !self.attached.contains(session) {
                    return;
                }
                if self.last_seq.get(session).is_some_and(|&last| seq <= last) {
                    return;
                }
                self.last_seq.insert(session.to_owned(), seq);
                self.inbox.push(match message {
                    Message::Output {
                        session, seq, data, ..
                    } => TerminalEvent::Output { session, seq, data },
                    Message::Exit {
                        session,
                        seq,
                        exit_code,
                        signal,
                    } => TerminalEvent::Exit {
                        session,
                        seq,
                        exit_code,
                        signal,
                    },
                    Message::Restarted {
                        session,
                        seq,
                        history,
                    } => TerminalEvent::Restarted {
                        session,
                        seq,
                        history,
                    },
                    _ => return,
                });
            }
            Message::Attach { .. } | Message::Detach { .. } | Message::Write { .. } => {}
        }
    }

    fn drop_link(&mut self) {
        if let Some(mut live) = self.link.take() {
            let _ = live.ws.close(None);
            let _ = live.ws.flush();
            let _ = self.poll.registry().deregister(live.ws.get_mut().tcp());
        }
        self.idle_close_at = None;
    }

    fn fail(&mut self, failure: Failure) {
        let was_live = self.link.is_some();
        if let Some(mut live) = self.link.take() {
            let _ = self.poll.registry().deregister(live.ws.get_mut().tcp());
        }
        self.idle_close_at = None;
        match &failure {
            Failure::Shutdown => return,
            Failure::Http(status) => {
                log::info!("terminal ws refused: HTTP {status}");
                if matches!(status, 401 | 403) {
                    self.inbox
                        .push(TerminalEvent::AuthRejected { status: *status });
                }
            }
            Failure::Io(reason) => {
                if was_live {
                    log::info!("terminal ws closed: {reason}");
                } else {
                    log::info!("terminal ws connect failed: {reason}");
                }
            }
        }
        if self.attached.is_empty() {
            self.retry_at = None;
            return;
        }
        self.failures += 1;
        let delay = backoff(self.failures);
        self.retry_at = Some(Instant::now() + delay);
        self.inbox.push(TerminalEvent::Reconnecting {
            attempt: self.failures,
            retry_in: delay,
        });
    }

    fn connect(&mut self) {
        match self.open() {
            Ok(ws) => {
                let now = Instant::now();
                self.link = Some(Live {
                    ws,
                    ping_at: now + KEEPALIVE_INTERVAL,
                    pong_deadline: None,
                });
                self.failures = 0;
                self.retry_at = None;
                let reconnect = self.ever_connected;
                self.ever_connected = true;
                log::info!("terminal ws connected to {}", self.target.host);
                self.inbox.push(TerminalEvent::Connected { reconnect });
                self.send(&Message::Hello);
                let sessions: Vec<String> = self.attached.iter().cloned().collect();
                for session in sessions {
                    self.last_seq.remove(&session);
                    self.send(&Message::Attach { session });
                }
                let pending = std::mem::take(&mut self.pending);
                self.pending_bytes = 0;
                for (session, data) in pending {
                    if self.attached.contains(&session) {
                        self.send_write(&session, &data);
                    }
                }
                self.pump();
            }
            Err(failure) => self.fail(failure),
        }
    }

    /// Connect, TLS, upgrade — all non-blocking with one deadline.
    fn open(&mut self) -> Result<WebSocket<Stream>, Failure> {
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let url_token = match self.config.auth {
            WsAuth::UrlToken => Some(
                self.config
                    .http
                    .mint_url_token()
                    .map_err(|e| match e.status() {
                        Some(status) => Failure::Http(status),
                        None => Failure::Io(e.to_string()),
                    })?
                    .token,
            ),
            WsAuth::BearerHeader => None,
        };
        let url = self
            .target
            .ws_url(url_token.as_ref().map(pc_client::Secret::expose));
        let mut request = url
            .into_client_request()
            .map_err(|e| Failure::Io(e.to_string()))?;
        let origin = self
            .config
            .origin
            .clone()
            .unwrap_or_else(|| self.target.origin());
        let headers = request.headers_mut();
        if let Ok(v) = HeaderValue::from_str(&origin) {
            headers.insert("Origin", v);
        }
        if self.config.auth == WsAuth::BearerHeader
            && let Some(token) = self.config.http.token()
            && let Ok(mut v) = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
        {
            v.set_sensitive(true);
            headers.insert("Authorization", v);
        }
        headers.insert(
            "User-Agent",
            HeaderValue::from_static(concat!("pichamber-native/", env!("CARGO_PKG_VERSION"))),
        );

        let tcp = self.connect_tcp(deadline)?;
        let stream = if self.target.tls {
            let config = tls_config().map_err(|e| Failure::Io(e.to_string()))?;
            let name = rustls::pki_types::ServerName::try_from(self.target.host.clone())
                .map_err(|e| Failure::Io(e.to_string()))?;
            let conn = rustls::ClientConnection::new(config, name)
                .map_err(|e| Failure::Io(e.to_string()))?;
            Stream::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
        } else {
            Stream::Plain(tcp)
        };

        let ws_config = WebSocketConfig::default().max_message_size(Some(16 << 20));
        let mut attempt = tungstenite::client::client_with_config(request, stream, Some(ws_config));
        let mut events = Events::with_capacity(4);
        loop {
            match attempt {
                Ok((ws, _response)) => return Ok(ws),
                Err(HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                    return Err(Failure::Http(response.status().as_u16()));
                }
                Err(HandshakeError::Failure(e)) => return Err(Failure::Io(e.to_string())),
                Err(HandshakeError::Interrupted(mid)) => {
                    self.wait(&mut events, deadline)?;
                    attempt = mid.handshake();
                }
            }
        }
    }

    /// Wait for socket readiness (or a short tick) before the deadline.
    fn wait(&mut self, events: &mut Events, deadline: Instant) -> Result<(), Failure> {
        if self.shutdown.load(Ordering::SeqCst) {
            return Err(Failure::Shutdown);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(Failure::Io("connection timed out".into()));
        }
        // Short tick as a safety net for edge-triggered readiness during
        // the handshake only; the live loop never polls.
        let timeout = (deadline - now).min(Duration::from_millis(100));
        match self.poll.poll(events, Some(timeout)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(Failure::Io(e.to_string())),
        }
    }

    fn connect_tcp(&mut self, deadline: Instant) -> Result<TcpStream, Failure> {
        let addrs = (self.target.host.as_str(), self.target.port)
            .to_socket_addrs()
            .map_err(|e| Failure::Io(e.to_string()))?;
        let mut last = Failure::Io("no address".into());
        let mut events = Events::with_capacity(4);
        for addr in addrs {
            let mut stream = match TcpStream::connect(addr) {
                Ok(s) => s,
                Err(e) => {
                    last = Failure::Io(e.to_string());
                    continue;
                }
            };
            if let Err(e) = self.poll.registry().register(
                &mut stream,
                SOCKET,
                Interest::READABLE | Interest::WRITABLE,
            ) {
                last = Failure::Io(e.to_string());
                continue;
            }
            let result = loop {
                if let Err(f) = self.wait(&mut events, deadline) {
                    break Err(f);
                }
                if let Ok(Some(e)) | Err(e) = stream.take_error() {
                    break Err(Failure::Io(e.to_string()));
                }
                match stream.peer_addr() {
                    Ok(_) => break Ok(()),
                    Err(e)
                        if e.kind() == io::ErrorKind::NotConnected
                            || e.raw_os_error() == Some(EINPROGRESS) =>
                    {
                        continue;
                    }
                    Err(e) => break Err(Failure::Io(e.to_string())),
                }
            };
            match result {
                Ok(()) => {
                    let _ = stream.set_nodelay(true);
                    return Ok(stream);
                }
                Err(Failure::Shutdown) => {
                    let _ = self.poll.registry().deregister(&mut stream);
                    return Err(Failure::Shutdown);
                }
                Err(f) => {
                    let _ = self.poll.registry().deregister(&mut stream);
                    last = f;
                }
            }
        }
        Err(last)
    }
}

/// `EINPROGRESS`: some platforms report it from `getpeername` while the
/// non-blocking connect is still in flight (mio's documented check).
#[cfg(target_os = "linux")]
const EINPROGRESS: i32 = 115;
#[cfg(all(unix, not(target_os = "linux")))]
const EINPROGRESS: i32 = 36;
#[cfg(not(unix))]
const EINPROGRESS: i32 = -1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_matches_browser() {
        let ms: Vec<u128> = (1..=6).map(|n| backoff(n).as_millis()).collect();
        assert_eq!(ms, vec![500, 1000, 2000, 4000, 8000, 8000]);
        assert_eq!(backoff(100).as_millis(), 8000);
    }

    #[test]
    fn urls_and_origins() {
        let t = parse_base("http://127.0.0.1:3902").unwrap();
        assert_eq!(t.ws_url(None), "ws://127.0.0.1:3902/api/terminal/ws");
        assert_eq!(t.origin(), "http://127.0.0.1:3902");
        assert_eq!((t.host.as_str(), t.port, t.tls), ("127.0.0.1", 3902, false));

        let t = parse_base("https://box.example/pc/").unwrap();
        assert_eq!(
            t.ws_url(Some("oc_url_a+b")),
            "wss://box.example/pc/api/terminal/ws?oc_url_token=oc_url_a%2Bb"
        );
        assert_eq!(t.origin(), "https://box.example");
        assert_eq!(t.port, 443);

        let t = parse_base("http://[::1]:80").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 80));
        assert!(parse_base("ftp://x").is_err());
    }
}
