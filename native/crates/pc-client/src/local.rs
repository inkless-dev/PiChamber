//! Local mode: run `pichamber serve` as a child process
//! (`packages/web/bin/lib/DOCUMENTATION.md`).
//!
//! - Command: `<node> <cli.js> serve --foreground --port <port> --quiet`
//!   with `PICHAMBER_DATA_DIR=<data_dir>`. Non-TTY plus `--quiet` keeps the
//!   CLI non-interactive; in foreground quiet mode it prints `<port>\n` on
//!   stdout once listening (after writing the run file).
//! - The CLI rejects `--port 0` (1..=65535 only; no flag means 3000 or the
//!   next free port), so by default we pick a free loopback port ourselves
//!   and pass it explicitly. A lost race just fails the start and the
//!   supervisor retries with a new port.
//! - Run file: `<data_dir>/run/pichamber-<port>.json` (mode 0600) holds the
//!   local CLI token (`cliToken`), accepted only as a bearer token on a
//!   direct loopback request. It is a secret: kept in [`Secret`], never
//!   logged, never persisted elsewhere.
//! - Stop: `POST /api/system/shutdown` (with the token), then SIGTERM on
//!   Unix, then kill.
//! - [`LocalSupervisor`] restarts a crashed server with backoff.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;

use crate::http::{CallOptions, HttpClient, Method};
use crate::secret::Secret;

/// How to launch the local server.
#[derive(Debug, Clone)]
pub struct LocalServerConfig {
    /// The Node (or Bun) executable.
    pub program: PathBuf,
    /// `packages/web/bin/cli.js`.
    pub cli_js: PathBuf,
    /// Private data directory (`PICHAMBER_DATA_DIR`).
    pub data_dir: PathBuf,
    /// `None` picks a free loopback port at each start.
    pub port: Option<u16>,
    /// Extra `serve` flags.
    pub extra_args: Vec<String>,
    /// Extra environment (e.g. `HOME` for tests).
    pub env: Vec<(String, String)>,
    /// Boot deadline (first start can install the Pi daemon runtime).
    pub start_timeout: Duration,
}

impl LocalServerConfig {
    pub fn new(
        program: impl Into<PathBuf>,
        cli_js: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            program: program.into(),
            cli_js: cli_js.into(),
            data_dir: data_dir.into(),
            port: None,
            extra_args: Vec::new(),
            env: Vec::new(),
            start_timeout: Duration::from_secs(60),
        }
    }

    /// The argument list after the program, for `port`.
    pub fn args(&self, port: u16) -> Vec<String> {
        let mut args = vec![
            self.cli_js.to_string_lossy().into_owned(),
            "serve".into(),
            "--foreground".into(),
            "--port".into(),
            port.to_string(),
            "--quiet".into(),
        ];
        args.extend(self.extra_args.iter().cloned());
        args
    }
}

/// The parts of a run file the client uses.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFile {
    pub port: u16,
    pub cli_token: Option<Secret>,
    pub launch_mode: Option<String>,
    pub has_ui_password: bool,
    pub api_only: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunFileWire {
    port: u16,
    #[serde(default)]
    cli_token: Option<String>,
    #[serde(default)]
    launch_mode: Option<String>,
    #[serde(default)]
    has_ui_password: bool,
    #[serde(default)]
    api_only: bool,
}

/// `<data_dir>/run/pichamber-<port>.json`.
pub fn run_file_path(data_dir: &Path, port: u16) -> PathBuf {
    data_dir.join("run").join(format!("pichamber-{port}.json"))
}

/// Parse a run file's JSON.
pub fn parse_run_file(text: &str) -> anyhow::Result<RunFile> {
    let wire: RunFileWire = serde_json::from_str(text).context("run file is not valid JSON")?;
    Ok(RunFile {
        port: wire.port,
        cli_token: wire.cli_token.filter(|t| !t.is_empty()).map(Secret::new),
        launch_mode: wire.launch_mode,
        has_ui_password: wire.has_ui_password,
        api_only: wire.api_only,
    })
}

pub fn read_run_file(path: &Path) -> anyhow::Result<RunFile> {
    parse_run_file(
        &std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
    )
}

/// A currently free loopback port (released before returning).
pub fn pick_free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

/// The port line the CLI prints in quiet mode: `<port>` or
/// `<port> pass:<generated>` (the password part is dropped unread).
pub fn parse_port_line(line: &str) -> Option<u16> {
    let first = line.split_whitespace().next()?;
    first.parse::<u16>().ok().filter(|p| *p != 0)
}

/// A running local server.
pub struct LocalServer {
    child: Child,
    /// Kills the server when the app's last handle closes (the app exits or crashes).
    #[cfg(windows)]
    _job: Option<Job>,
    pub port: u16,
    pub base_url: String,
    pub token: Option<Secret>,
    stderr_tail: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl std::fmt::Debug for LocalServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalServer")
            .field("pid", &self.child.id())
            .field("port", &self.port)
            .field("base_url", &self.base_url)
            .field("token", &self.token)
            .finish()
    }
}

impl LocalServer {
    /// Spawn and wait until `/health` answers. Blocks up to
    /// `config.start_timeout`; run it on a worker.
    pub fn start(config: &LocalServerConfig) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&config.data_dir).context("creating the data directory")?;
        let requested = match config.port {
            Some(port) => port,
            None => pick_free_port().context("finding a free port")?,
        };
        let mut command = Command::new(&config.program);
        command
            .args(config.args(requested))
            .env("PICHAMBER_DATA_DIR", &config.data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &config.env {
            command.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(target_os = "linux")]
        #[allow(unsafe_code)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: only async-signal-safe calls between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    // SIGTERM (graceful) when the spawning thread's process dies, even by SIGKILL,
                    // so a crashed or killed app never leaves a server behind.
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    // The parent may already be gone (raced before prctl).
                    if libc::getppid() == 1 {
                        return Err(std::io::Error::other("parent exited"));
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn().context("spawning the PiChamber server")?;
        #[cfg(windows)]
        let job = kill_on_close_job(&child);
        let (port_tx, port_rx) = channel();
        let stdout = child.stdout.take().expect("piped stdout");
        std::thread::spawn(move || {
            let mut sent = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !sent && let Some(port) = parse_port_line(&line) {
                    sent = port_tx.send(port).is_ok();
                }
            }
        });
        let stderr_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let tail = std::sync::Arc::clone(&stderr_tail);
        let stderr = child.stderr.take().expect("piped stderr");
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut tail = tail
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if tail.len() == 8 {
                    tail.remove(0);
                }
                tail.push(line.chars().take(300).collect());
            }
        });
        let deadline = Instant::now() + config.start_timeout;
        let mut server = Self {
            child,
            #[cfg(windows)]
            _job: job,
            port: 0,
            base_url: String::new(),
            token: None,
            stderr_tail,
        };
        let port = loop {
            match port_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(port) => break port,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {}
            }
            if let Some(status) = server.child.try_wait()? {
                bail!(
                    "server exited during start ({status}): {}",
                    server.stderr_summary()
                );
            }
            if Instant::now() >= deadline {
                server.kill();
                bail!(
                    "server did not report a port in time: {}",
                    server.stderr_summary()
                );
            }
        };
        server.port = port;
        server.base_url = format!("http://127.0.0.1:{port}");
        let run_file = run_file_path(&config.data_dir, port);
        let run = loop {
            match read_run_file(&run_file) {
                Ok(run) if run.port == port => break run,
                _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                Ok(_) => bail!("run file names another port"),
                Err(error) => return Err(error),
            }
        };
        server.token = run.cli_token;
        let http = server.http();
        loop {
            let ok = http.json::<_, serde_json::Value>(
                Method::Get,
                "/health",
                &[],
                None::<&()>,
                CallOptions::timeout(Duration::from_secs(2)).no_retry(),
            );
            if ok.is_ok() {
                return Ok(server);
            }
            if let Some(status) = server.child.try_wait()? {
                bail!(
                    "server exited during start ({status}): {}",
                    server.stderr_summary()
                );
            }
            if Instant::now() >= deadline {
                server.kill();
                bail!("server did not become healthy in time");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A client for this server with the local CLI token.
    pub fn http(&self) -> HttpClient {
        HttpClient::new(self.base_url.clone(), self.token.clone())
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// `Some` once the process has exited.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    fn stderr_summary(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|t| t.join(" | "))
            .unwrap_or_default()
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn wait_for_exit(&mut self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Graceful stop: shutdown request, then SIGTERM (Unix), then kill. `requested` hears once
    /// the shutdown request has been answered (or failed), so a quitting app can stop waiting.
    pub fn stop(mut self, grace: Duration, requested_tx: Option<Sender<()>>) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            if let Some(tx) = requested_tx {
                let _ = tx.send(());
            }
            return;
        }
        let requested = self
            .http()
            .empty(
                Method::Post,
                "/api/system/shutdown",
                &[],
                None::<&()>,
                CallOptions::timeout(Duration::from_millis(1500)).no_retry(),
            )
            .is_ok();
        if let Some(tx) = requested_tx {
            let _ = tx.send(());
        }
        if requested && self.wait_for_exit(grace) {
            return;
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(self.child.id().to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if self.wait_for_exit(grace) {
                return;
            }
        }
        self.kill();
    }
}

/// What the supervisor reports.
#[derive(Debug, Clone, PartialEq)]
pub enum LocalEvent {
    /// Ready. The port and token change on every start.
    Started {
        port: u16,
        base_url: String,
        token: Option<Secret>,
    },
    StartFailed {
        error: String,
        retry_in: Duration,
    },
    Exited {
        code: Option<i32>,
        retry_in: Duration,
    },
    Stopped,
}

/// Restart delays after a crash or failed start; reset once a server ran
/// for [`STABLE_AFTER`].
pub const RESTART_BACKOFF: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(500);

/// Keeps a local server running until stopped.
pub struct LocalSupervisor {
    /// A stop request, with an optional channel told once the server was asked to shut down.
    stop: Sender<Option<Sender<()>>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LocalSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalSupervisor").finish_non_exhaustive()
    }
}

impl LocalSupervisor {
    pub fn start(
        config: LocalServerConfig,
        on_event: impl Fn(LocalEvent) + Send + 'static,
    ) -> Self {
        let (stop, stop_rx) = channel::<Option<Sender<()>>>();
        let thread = std::thread::Builder::new()
            .name("pc-local-server".into())
            .spawn(move || {
                let mut failures = 0usize;
                loop {
                    let started_at = Instant::now();
                    let (event, retry_in) = match LocalServer::start(&config) {
                        Ok(mut server) => {
                            on_event(LocalEvent::Started {
                                port: server.port,
                                base_url: server.base_url.clone(),
                                token: server.token.clone(),
                            });
                            let status = loop {
                                match stop_rx.recv_timeout(POLL) {
                                    Ok(ack) => {
                                        server.stop(Duration::from_secs(5), ack);
                                        on_event(LocalEvent::Stopped);
                                        return;
                                    }
                                    Err(RecvTimeoutError::Disconnected) => {
                                        server.stop(Duration::from_secs(5), None);
                                        on_event(LocalEvent::Stopped);
                                        return;
                                    }
                                    Err(RecvTimeoutError::Timeout) => {}
                                }
                                if let Ok(Some(status)) = server.try_wait() {
                                    break status;
                                }
                            };
                            if started_at.elapsed() >= STABLE_AFTER {
                                failures = 0;
                            }
                            let retry_in = RESTART_BACKOFF[failures.min(RESTART_BACKOFF.len() - 1)];
                            (
                                LocalEvent::Exited {
                                    code: status.code(),
                                    retry_in,
                                },
                                retry_in,
                            )
                        }
                        Err(error) => {
                            let retry_in = RESTART_BACKOFF[failures.min(RESTART_BACKOFF.len() - 1)];
                            (
                                LocalEvent::StartFailed {
                                    error: format!("{error:#}"),
                                    retry_in,
                                },
                                retry_in,
                            )
                        }
                    };
                    failures += 1;
                    on_event(event);
                    match stop_rx.recv_timeout(retry_in) {
                        Ok(ack) => {
                            if let Some(ack) = ack {
                                let _ = ack.send(());
                            }
                            on_event(LocalEvent::Stopped);
                            return;
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            on_event(LocalEvent::Stopped);
                            return;
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                }
            })
            .expect("spawn local server supervisor");
        Self {
            stop,
            thread: Some(thread),
        }
    }

    /// Stop the server cleanly and wait for it.
    pub fn stop(mut self) {
        self.shutdown();
    }

    /// Stop for an app that is quitting: ask the server to shut down, wait at most `wait` for
    /// that request to be answered, and return without joining. The server finishes on its
    /// own; if the app exits first it still goes (SIGTERM on Linux, the kill-on-close job on
    /// Windows), so the window never waits on its shutdown.
    pub fn stop_detached(mut self, wait: Duration) {
        let (tx, rx) = channel();
        if self.stop.send(Some(tx)).is_ok() {
            let _ = rx.recv_timeout(wait);
        }
        // Dropping the handle detaches the thread.
        self.thread.take();
    }

    fn shutdown(&mut self) {
        let _ = self.stop.send(None);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LocalSupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// `anyhow` helper for callers that need a plain error.
pub fn require_token(run: &RunFile) -> anyhow::Result<Secret> {
    run.cli_token
        .clone()
        .ok_or_else(|| anyhow!("run file has no local CLI token"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_line_and_run_file() {
        assert_eq!(parse_port_line("51234\n"), Some(51234));
        assert_eq!(parse_port_line("51234 pass:secret"), Some(51234));
        assert_eq!(parse_port_line("Starting PiChamber"), None);
        assert_eq!(parse_port_line("0"), None);
        let run = parse_run_file(r#"{"port":51234,"launchMode":"foreground","hasUiPassword":false,"cliToken":"tok","apiOnly":false,"startedAt":1}"#).unwrap();
        assert_eq!(run.port, 51234);
        assert_eq!(run.cli_token.as_ref().map(Secret::expose), Some("tok"));
        assert!(!format!("{run:?}").contains("tok\""));
        assert_eq!(
            run_file_path(Path::new("/d"), 5),
            PathBuf::from("/d/run/pichamber-5.json")
        );
        let config = LocalServerConfig::new("node", "/w/bin/cli.js", "/d");
        assert_eq!(
            config.args(4100),
            [
                "/w/bin/cli.js",
                "serve",
                "--foreground",
                "--port",
                "4100",
                "--quiet"
            ]
        );
        assert_ne!(pick_free_port().unwrap(), 0);
    }
}

/// A Windows job object with `KILL_ON_JOB_CLOSE`; closing it ends every process in it.
#[cfg(windows)]
pub(crate) struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
#[allow(unsafe_code)]
// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}

#[cfg(windows)]
#[allow(unsafe_code)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateJobObjectW and is closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn kill_on_close_job(child: &Child) -> Option<Job> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    // SAFETY: plain Win32 calls on handles we own; the struct is zero-initialisable.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let job = Job(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 || AssignProcessToJobObject(job.0, child.as_raw_handle() as _) == 0 {
            log::warn!("could not tie the local server to the app's lifetime");
            return None;
        }
        Some(job)
    }
}
