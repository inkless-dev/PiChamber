//! A fake PiChamber server that replays recorded fixture traffic
//! (`tools/fixtures/recorded`, written by `tools/fixtures/record.mjs`).
//! One session per scenario; a prompt streams that scenario's frames at
//! their recorded times. See `README.md`.

pub mod fixtures;
mod http;
mod hub;
mod replay;
mod routes;

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hub::{Shared, State};

/// Read timeout for a request head and body (SSE responses only write).
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    /// 0 picks an ephemeral port.
    pub port: u16,
    /// Playback speed: 2.0 replays twice as fast.
    pub speed: f64,
    pub scenario_dir: PathBuf,
    /// Interval of `event: heartbeat` frames (15 s like the real server).
    pub heartbeat: Duration,
    /// Fixed stream epoch; a fresh one per process when `None`.
    pub stream_epoch: Option<String>,
    /// Extension controls appended to every session's own, for testing control kinds the
    /// recordings lack (menus, long cycles).
    pub extra_controls: Vec<serde_json::Value>,
}

impl Config {
    /// `native/tools/fixtures/recorded` in this checkout.
    pub fn default_scenario_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/recorded")
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 4900,
            speed: 1.0,
            scenario_dir: Self::default_scenario_dir(),
            heartbeat: Duration::from_secs(15),
            stream_epoch: None,
            extra_controls: Vec::new(),
        }
    }
}

/// A running server. Dropping it stops accepting, ends every event stream
/// and stops replays.
pub struct Server {
    addr: SocketAddr,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(config: Config) -> io::Result<Server> {
        if !(config.speed.is_finite() && config.speed > 0.0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "speed must be > 0",
            ));
        }
        let mut scenarios = fixtures::load_dir(&config.scenario_dir)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        for scenario in &mut scenarios {
            if let Some(controls) = scenario.create["extensionControls"].as_array_mut() {
                controls.extend(config.extra_controls.iter().cloned());
            }
        }
        let listener = TcpListener::bind((config.host.as_str(), config.port))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(scenarios.len())),
            scenarios,
            epoch: config.stream_epoch.unwrap_or_else(fresh_epoch),
            speed: config.speed,
            heartbeat: config.heartbeat,
            shutdown: AtomicBool::new(false),
            commands: std::fs::read_to_string(config.scenario_dir.join("commands.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|v| v.get("commands").cloned())
                .unwrap_or_else(|| serde_json::json!([])),
        });
        let accept_shared = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("replay-accept".into())
            .spawn(move || accept_loop(listener, accept_shared))?;
        Ok(Server {
            addr,
            shared,
            accept: Some(accept),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:<port>` (loopback even when bound to 0.0.0.0).
    pub fn base_url(&self) -> String {
        format!("http://{}", self.loopback_addr())
    }

    pub fn stream_epoch(&self) -> &str {
        &self.shared.epoch
    }

    /// Scenario names in session-list order.
    pub fn scenarios(&self) -> Vec<(String, String)> {
        self.shared
            .scenarios
            .iter()
            .map(|s| (s.name.clone(), s.session_id.clone()))
            .collect()
    }

    /// Block until the accept loop ends (never, short of a fatal error).
    pub fn wait(mut self) {
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }

    fn loopback_addr(&self) -> SocketAddr {
        if self.addr.ip().is_unspecified() {
            SocketAddr::from((Ipv4Addr::LOCALHOST, self.addr.port()))
        } else {
            self.addr
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.lock().close_all();
        // Wake the blocking accept.
        let _ = TcpStream::connect_timeout(&self.loopback_addr(), Duration::from_secs(1));
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for conn in listener.incoming() {
        if shared.shutdown.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut conn) = conn else { continue };
        let shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("replay-conn".into())
            .spawn(move || {
                let _ = conn.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
                let _ = conn.set_nodelay(true);
                match http::read_request(&conn) {
                    Ok(Some(request)) => {
                        let _ = routes::handle(&shared, request, &mut conn);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        let _ = http::write_error(&mut conn, 400, "INVALID_ARGUMENT");
                    }
                }
            });
    }
}

/// 32 hex chars like the daemon's epoch; unique per process start.
fn fresh_epoch() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{:016x}{:016x}",
        nanos as u64,
        u64::from(std::process::id())
    )
}
