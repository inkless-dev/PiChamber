//! End-to-end benchmarks for `pichamber-native` (plan N1.9, §5.1 and §6.3).
//!
//! `bench [idle|stream|stream-long|scroll|all]... [--out FILE] [--display :0] [--log-dir DIR]
//! [--port 4900] [--speed 1.0] [--long-speed 4.0]`
//!
//! Each scenario starts the release app (and the replay server when it needs one) with
//! `--frame-log`, drives it, reads the per-frame JSONL back and reports frame times. Every
//! process it starts is killed when the scenario ends, including on panic. See README.md.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const EPOCH: &str = "be5c0000000000000000000000000001";
/// Time for the frame log's 250 ms flush to land before the app is killed.
const FLUSH_WAIT: Duration = Duration::from_millis(600);

struct Opts {
    scenarios: Vec<String>,
    out: PathBuf,
    display: String,
    log_dir: PathBuf,
    port: u16,
    speed: f64,
    long_speed: f64,
    root: PathBuf,
}

fn parse_opts() -> Result<Opts, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(|e| format!("workspace root: {e}"))?;
    let mut opts = Opts {
        scenarios: Vec::new(),
        out: root.join("target/bench/results.json"),
        display: std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into()),
        log_dir: std::env::temp_dir().join(format!("pichamber-bench-{}", std::process::id())),
        port: 4900,
        speed: 1.0,
        long_speed: 4.0,
        root,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--out" => opts.out = value("--out")?.into(),
            "--display" => opts.display = value("--display")?,
            "--log-dir" => opts.log_dir = value("--log-dir")?.into(),
            "--port" => opts.port = value("--port")?.parse().map_err(|_| "bad --port")?,
            "--speed" => opts.speed = value("--speed")?.parse().map_err(|_| "bad --speed")?,
            "--long-speed" => {
                opts.long_speed = value("--long-speed")?
                    .parse()
                    .map_err(|_| "bad --long-speed")?;
            }
            "idle" | "stream" | "stream-long" | "scroll" => opts.scenarios.push(arg),
            "all" => opts.scenarios.extend(
                ["idle", "stream", "stream-long", "scroll"]
                    .iter()
                    .map(|s| s.to_string()),
            ),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if opts.scenarios.is_empty() {
        opts.scenarios = vec!["idle".into(), "stream".into()];
    }
    Ok(opts)
}

/// Kills and reaps every process it holds when dropped (normal exit or panic).
#[derive(Default)]
struct Procs(Vec<(&'static str, Child)>);

impl Procs {
    fn push(&mut self, name: &'static str, child: Child) -> u32 {
        let pid = child.id();
        self.0.push((name, child));
        pid
    }
}

impl Drop for Procs {
    fn drop(&mut self) {
        for (name, child) in self.0.iter_mut().rev() {
            if let Ok(None) = child.try_wait() {
                let _ = child.kill();
            }
            if child.wait().is_err() {
                eprintln!("bench: could not reap {name}");
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    t_ms: f64,
    dt_ms: f64,
    render_us: f64,
    drained: Option<f64>,
    remaining: Option<f64>,
}

fn read_frames(path: &Path) -> Vec<Frame> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|v| Frame {
            t_ms: v["t_ms"].as_f64().unwrap_or(0.0),
            dt_ms: v["dt_ms"].as_f64().unwrap_or(0.0),
            render_us: v["render_us"].as_f64().unwrap_or(0.0),
            drained: v["drained"].as_f64(),
            remaining: v["remaining"].as_f64(),
        })
        .collect()
}

/// Nearest-rank percentiles of a sample.
fn pct(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * v.len() as f64).ceil().max(1.0) as usize;
    Some(v[rank.min(v.len()) - 1])
}

fn dist(values: &[f64]) -> Value {
    json!({
        "n": values.len(),
        "p50": pct(values, 50.0),
        "p95": pct(values, 95.0),
        "p99": pct(values, 99.0),
        "max": pct(values, 100.0),
    })
}

/// Frame statistics for frames whose `t_ms` falls in `[from, to]` (app clock).
fn frame_stats(frames: &[Frame], from: f64, to: f64) -> Value {
    let inside: Vec<&Frame> = frames
        .iter()
        .filter(|f| f.t_ms >= from && f.t_ms <= to)
        .collect();
    // The first frame's dt reaches back before the window (often an idle gap).
    let dts: Vec<f64> = inside.iter().skip(1).map(|f| f.dt_ms).collect();
    let render: Vec<f64> = inside.iter().map(|f| f.render_us).collect();
    let drained: Vec<f64> = inside.iter().filter_map(|f| f.drained).collect();
    let remaining: Vec<f64> = inside.iter().filter_map(|f| f.remaining).collect();
    let secs = ((to - from) / 1000.0).max(1e-9);
    json!({
        "window_ms": to - from,
        "frames": inside.len(),
        "fps": inside.len() as f64 / secs,
        "dt_ms": dist(&dts),
        "render_us": dist(&render),
        "render_over_16ms": render.iter().filter(|&&r| r > 16_667.0).count(),
        "gaps_over_33ms": dts.iter().filter(|&&d| d > 33.4).count(),
        "drained_per_frame": if drained.is_empty() { Value::Null } else { dist(&drained) },
        "remaining_max": pct(&remaining, 100.0),
        "remaining_nonzero_frames": remaining.iter().filter(|&&r| r > 0.0).count(),
    })
}

fn clk_tck() -> f64 {
    Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(100.0)
}

/// utime + stime of a process (all threads), in clock ticks. Linux only.
fn cpu_ticks(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the parenthesised command name start at field 3 (state).
    let rest = &stat[stat.rfind(')')? + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}

/// RssAnon in KiB (§6.3 memory metric).
fn rss_anon_kib(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("RssAnon:"))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
}

/// Wait for startup to finish: at least 2 s, then until the frame log has not grown for 1 s
/// (it flushes within 250 ms of a frame), at most 15 s. Returns the settle time in ms.
fn settle(log: &Path, spawned: Instant) -> f64 {
    let size = || std::fs::metadata(log).map_or(0, |m| m.len());
    sleep(Duration::from_secs(2));
    let (mut last, mut quiet_since) = (size(), Instant::now());
    while spawned.elapsed() < Duration::from_secs(15)
        && quiet_since.elapsed() < Duration::from_secs(1)
    {
        sleep(Duration::from_millis(100));
        let now = size();
        if now != last {
            (last, quiet_since) = (now, Instant::now());
        }
    }
    spawned.elapsed().as_secs_f64() * 1e3
}

struct CpuMeter {
    pid: u32,
    ticks: Option<u64>,
    at: Instant,
}

impl CpuMeter {
    fn start(pid: u32) -> Self {
        Self {
            pid,
            ticks: cpu_ticks(pid),
            at: Instant::now(),
        }
    }

    /// Percent of one core since `start`.
    fn percent(&self) -> Option<f64> {
        let now = cpu_ticks(self.pid)?;
        let ticks = now.checked_sub(self.ticks?)? as f64;
        Some(ticks / clk_tck() / self.at.elapsed().as_secs_f64() * 100.0)
    }
}

struct Bench<'a> {
    opts: &'a Opts,
}

impl Bench<'_> {
    fn app_bin(&self) -> PathBuf {
        self.opts.root.join("target/release/pichamber-native")
    }

    fn fixture(&self, name: &str) -> String {
        self.opts
            .root
            .join(format!("tools/fixtures/recorded/{name}.rest.json"))
            .display()
            .to_string()
    }

    /// Start the app with `--frame-log`; returns its pid, the log path and the spawn instant
    /// (the app's `t_ms` origin is a few ms after it).
    fn spawn_app(
        &self,
        procs: &mut Procs,
        tag: &str,
        args: &[&str],
    ) -> Result<(u32, PathBuf, Instant), String> {
        let log = self.opts.log_dir.join(format!("{tag}.frames.jsonl"));
        let stderr = File::create(self.opts.log_dir.join(format!("{tag}.app.log")))
            .map_err(|e| e.to_string())?;
        let at = Instant::now();
        let child = Command::new(self.app_bin())
            .args(args)
            .arg("--frame-log")
            .arg(&log)
            .env("DISPLAY", &self.opts.display)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", self.app_bin().display()))?;
        Ok((procs.push("app", child), log, at))
    }

    /// Start the replay server; returns the session id of `fixture`.
    fn spawn_server(&self, procs: &mut Procs, fixture: &str, speed: f64) -> Result<String, String> {
        let bin = self.opts.root.join("target/release/replay-server");
        let mut child = Command::new(&bin)
            .args(["--port", &self.opts.port.to_string()])
            .args(["--stream-epoch", EPOCH, "--speed", &speed.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("spawn {}: {e}", bin.display()))?;
        let stdout = child.stdout.take().ok_or("no server stdout")?;
        procs.push("replay-server", child);
        let mut lines = BufReader::new(stdout).lines();
        let needle = format!("fixture {fixture}: session ");
        let mut id = None;
        for line in lines.by_ref() {
            let line = line.map_err(|e| e.to_string())?;
            if let Some(rest) = line.trim().strip_prefix(&needle) {
                id = Some(rest.trim().to_string());
                break;
            }
        }
        std::thread::spawn(move || lines.for_each(drop));
        id.ok_or(format!("replay-server printed no session for {fixture}"))
    }

    fn http(&self, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String), String> {
        let mut s = TcpStream::connect(("127.0.0.1", self.opts.port)).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        let body = body.unwrap_or("");
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .map_err(|e| e.to_string())?;
        let mut out = String::new();
        s.read_to_string(&mut out).map_err(|e| e.to_string())?;
        let status = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = out
            .split_once("\r\n\r\n")
            .map_or("", |(_, b)| b)
            .to_string();
        Ok((status, body))
    }

    fn is_streaming(&self, session: &str) -> Option<bool> {
        let (status, body) = self
            .http("GET", &format!("/api/pi/sessions/{session}"), None)
            .ok()?;
        if status != 200 {
            return None;
        }
        serde_json::from_str::<Value>(&body).ok()?["isStreaming"].as_bool()
    }

    fn idle(&self) -> Result<Value, String> {
        let mut procs = Procs::default();
        let detail = self.fixture("markdown");
        let (pid, log, at) = self.spawn_app(&mut procs, "idle", &["--detail", &detail])?;
        let measure = Duration::from_secs(5);
        let settle_ms = settle(&log, at);
        let cpu = CpuMeter::start(pid);
        let from = at.elapsed().as_secs_f64() * 1e3;
        sleep(measure);
        let to = at.elapsed().as_secs_f64() * 1e3;
        let cpu_pct = cpu.percent();
        let rss = rss_anon_kib(pid);
        sleep(FLUSH_WAIT);
        drop(procs);
        let frames = read_frames(&log);
        let stats = frame_stats(&frames, from, to);
        let n = stats["frames"].as_u64().unwrap_or(u64::MAX);
        let pass = n == 0 && cpu_pct.is_some_and(|c| c < 1.0);
        Ok(json!({
            "scenario": "idle",
            "args": ["--detail", "tools/fixtures/recorded/markdown.rest.json"],
            "frames_total": frames.len(),
            "frames_before_window": frames.iter().filter(|f| f.t_ms < from).count(),
            "settle_ms": settle_ms,
            "window": stats,
            "cpu_percent": cpu_pct,
            "rss_anon_kib": rss,
            "gate": { "rule": "0 frames and < 1% CPU over 5 s at rest", "pass": pass },
            "frame_log": log,
        }))
    }

    fn stream(&self, name: &str, fixture: &str, speed: f64) -> Result<Value, String> {
        let mut procs = Procs::default();
        let session = self.spawn_server(&mut procs, fixture, speed)?;
        let base = format!("http://127.0.0.1:{}", self.opts.port);
        let (pid, log, at) = self.spawn_app(
            &mut procs,
            name,
            &["--server", &base, "--session", &session],
        )?;
        // Connect, list, load the detail and attach SSE.
        let settle_ms = settle(&log, at);
        let cpu = CpuMeter::start(pid);
        let body = json!({
            "sessionId": session,
            "text": "bench",
            "streamEpoch": EPOCH,
            "messageId": format!("bench-msg-{name}"),
            "operationId": format!("bench-op-{name}"),
        })
        .to_string();
        let from = at.elapsed().as_secs_f64() * 1e3;
        let (status, reply) = self.http(
            "POST",
            &format!("/api/pi/sessions/{session}/prompt"),
            Some(&body),
        )?;
        if status != 202 {
            return Err(format!("prompt answered {status}: {reply}"));
        }
        let deadline = Instant::now() + Duration::from_secs(600);
        while self.is_streaming(&session) != Some(false) {
            if Instant::now() > deadline {
                return Err("stream did not end within 600 s".into());
            }
            sleep(Duration::from_millis(200));
        }
        let ended = at.elapsed().as_secs_f64() * 1e3;
        sleep(Duration::from_secs(1));
        let to = at.elapsed().as_secs_f64() * 1e3;
        let cpu_pct = cpu.percent();
        let rss = rss_anon_kib(pid);
        sleep(FLUSH_WAIT);
        drop(procs);
        let frames = read_frames(&log);
        let stats = frame_stats(&frames, from, to);
        // Frames after the window: the app may still be catching up or animating.
        let tail = frames.iter().filter(|f| f.t_ms > to).count();
        Ok(json!({
            "scenario": name,
            "fixture": fixture,
            "speed": speed,
            "session": session,
            "settle_ms": settle_ms,
            "stream_ms": ended - from,
            "frames_total": frames.len(),
            "window": stats,
            "frames_after_window": tail,
            "cpu_percent": cpu_pct,
            "rss_anon_kib": rss,
            "frame_log": log,
        }))
    }

    fn scroll(&self) -> Result<Value, String> {
        let script = self.opts.log_dir.join("xtest_wheel.py");
        std::fs::write(&script, XTEST_WHEEL).map_err(|e| e.to_string())?;
        let probe = Command::new("python3")
            .arg("-I")
            .arg(&script)
            .arg("probe")
            .env("DISPLAY", &self.opts.display)
            .output();
        match probe {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                return Ok(json!({
                    "scenario": "scroll",
                    "skipped": format!("XTest unavailable: {}", String::from_utf8_lossy(&o.stderr).trim()),
                }));
            }
            Err(e) => {
                return Ok(json!({ "scenario": "scroll", "skipped": format!("python3: {e}") }));
            }
        }
        let mut procs = Procs::default();
        let detail = self.fixture("long");
        let (pid, log, at) = self.spawn_app(&mut procs, "scroll", &["--detail", &detail])?;
        let settle_ms = settle(&log, at);
        let (clicks, interval_ms) = (90, 16);
        let cpu = CpuMeter::start(pid);
        let from = at.elapsed().as_secs_f64() * 1e3;
        let out = Command::new("python3")
            .arg("-I")
            .arg(&script)
            .args(["scroll", &clicks.to_string(), &interval_ms.to_string()])
            .env("DISPLAY", &self.opts.display)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "xtest scroll failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        sleep(Duration::from_millis(500));
        let to = at.elapsed().as_secs_f64() * 1e3;
        let cpu_pct = cpu.percent();
        sleep(FLUSH_WAIT);
        drop(procs);
        let frames = read_frames(&log);
        Ok(json!({
            "scenario": "scroll",
            "args": ["--detail", "tools/fixtures/recorded/long.rest.json"],
            "settle_ms": settle_ms,
            "wheel_clicks": clicks * 2,
            "click_interval_ms": interval_ms,
            "pointer": String::from_utf8_lossy(&out.stdout).trim(),
            "window": frame_stats(&frames, from, to),
            "cpu_percent": cpu_pct,
            "frame_log": log,
        }))
    }
}

/// Wheel events through XTest via ctypes (stdlib only; xdotool isn't installed here). Moves
/// the pointer into the transcript of the centered 1280x800 window, sends N wheel-down then N
/// wheel-up clicks, and puts the pointer back.
const XTEST_WHEEL: &str = r#"
import ctypes, ctypes.util, sys, time
x11 = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
xt = ctypes.CDLL(ctypes.util.find_library("Xtst") or "libXtst.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
for f in (x11.XDisplayWidth, x11.XDisplayHeight):
    f.argtypes = [ctypes.c_void_p, ctypes.c_int]
x11.XFlush.argtypes = [ctypes.c_void_p]
x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
x11.XQueryPointer.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.c_void_p] * 7
xt.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
xt.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
dpy = x11.XOpenDisplay(None)
if not dpy:
    sys.exit("cannot open display")
if sys.argv[1] == "probe":
    sys.exit(0)
n, interval = int(sys.argv[2]), int(sys.argv[3]) / 1000.0
w, h = x11.XDisplayWidth(dpy, 0), x11.XDisplayHeight(dpy, 0)
root = x11.XDefaultRootWindow(dpy)
r, c = ctypes.c_ulong(), ctypes.c_ulong()
px, py, wx, wy, m = (ctypes.c_int() for _ in range(5))
saved = x11.XQueryPointer(dpy, root, ctypes.byref(r), ctypes.byref(c), ctypes.byref(px), ctypes.byref(py), ctypes.byref(wx), ctypes.byref(wy), ctypes.byref(m))
tx, ty = w // 2 + 60, h // 2
xt.XTestFakeMotionEvent(dpy, -1, tx, ty, 0)
x11.XFlush(dpy)
time.sleep(0.3)
for button in (5, 4):
    for _ in range(n):
        xt.XTestFakeButtonEvent(dpy, button, 1, 0)
        xt.XTestFakeButtonEvent(dpy, button, 0, 0)
        x11.XFlush(dpy)
        time.sleep(interval)
if saved:
    xt.XTestFakeMotionEvent(dpy, -1, px.value, py.value, 0)
x11.XFlush(dpy)
x11.XCloseDisplay(dpy)
print(f"{tx},{ty} on {w}x{h}")
"#;

fn ms(v: &Value) -> String {
    v.as_f64().map_or("-".into(), |x| format!("{x:.1}"))
}

fn table(results: &[Value]) -> String {
    let mut s = String::from(
        "| scenario | window s | frames | fps | dt p50 / p95 / p99 / max ms | render p50 / p95 / p99 / max µs | gaps >33 ms | remaining max | CPU % | gate |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
    );
    for r in results {
        let name = r["scenario"].as_str().unwrap_or("?");
        if let Some(e) = r["error"].as_str().or(r["skipped"].as_str()) {
            s += &format!("| {name} | {e} |||||||||\n");
            continue;
        }
        let w = &r["window"];
        let d = &w["dt_ms"];
        let ru = &w["render_us"];
        let us = |v: &Value| v.as_f64().map_or("-".into(), |x| format!("{x:.0}"));
        s += &format!(
            "| {name} | {:.1} | {} | {:.1} | {} / {} / {} / {} | {} / {} / {} / {} | {} | {} | {} | {} |\n",
            w["window_ms"].as_f64().unwrap_or(0.0) / 1000.0,
            w["frames"],
            w["fps"].as_f64().unwrap_or(0.0),
            ms(&d["p50"]),
            ms(&d["p95"]),
            ms(&d["p99"]),
            ms(&d["max"]),
            us(&ru["p50"]),
            us(&ru["p95"]),
            us(&ru["p99"]),
            us(&ru["max"]),
            w["gaps_over_33ms"],
            w["remaining_max"],
            r["cpu_percent"]
                .as_f64()
                .map_or("-".into(), |c| format!("{c:.2}")),
            match r["gate"]["pass"].as_bool() {
                Some(true) => "pass",
                Some(false) => "FAIL",
                None => "",
            },
        );
    }
    s
}

fn main() -> ExitCode {
    let opts = match parse_opts() {
        Ok(o) => o,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("bench: {e}");
            }
            eprintln!(
                "usage: bench [idle|stream|stream-long|scroll|all]... [--out FILE] \
                 [--display :0] [--log-dir DIR] [--port 4900] [--speed 1.0] [--long-speed 4.0]"
            );
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = std::fs::create_dir_all(&opts.log_dir) {
        eprintln!("bench: {}: {e}", opts.log_dir.display());
        return ExitCode::FAILURE;
    }
    let bench = Bench { opts: &opts };
    if !bench.app_bin().exists() {
        eprintln!(
            "bench: {} missing; run `cargo build --release -p pc-app -p replay-server`",
            bench.app_bin().display()
        );
        return ExitCode::FAILURE;
    }
    let mut results = Vec::new();
    for name in &opts.scenarios {
        eprintln!("bench: {name}…");
        let result = match name.as_str() {
            "idle" => bench.idle(),
            "stream" => bench.stream("stream", "markdown", opts.speed),
            "stream-long" => bench.stream("stream-long", "long", opts.long_speed),
            _ => bench.scroll(),
        };
        results.push(result.unwrap_or_else(|e| json!({ "scenario": name, "error": e })));
        // Let the window close and the port free up between scenarios.
        sleep(Duration::from_millis(500));
    }
    let report = json!({
        "app": bench.app_bin(),
        "display": opts.display,
        "renderer": "whatever Vulkan driver the display offers (lavapipe on the dev VM)",
        "results": results,
    });
    if let Some(dir) = opts.out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(&report) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&opts.out, text) {
                eprintln!("bench: {}: {e}", opts.out.display());
            }
        }
        Err(e) => eprintln!("bench: {e}"),
    }
    println!("{}", table(&results));
    println!("JSON: {}", opts.out.display());
    let failed = results
        .iter()
        .any(|r| r["gate"]["pass"] == Value::Bool(false) || !r["error"].is_null());
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
