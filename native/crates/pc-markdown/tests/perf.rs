//! Highlighter micro benchmark (no criterion). Run with:
//! `cargo test -p pc-markdown --release --test perf -- --ignored --nocapture`
//!
//! Inputs: the first 2,000 lines of `PC_BENCH_TS` (default: the web UI's
//! `pi-session-store.ts`) and of `PC_BENCH_RS` (default: this workspace's crate sources, joined
//! in path order).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pc_markdown::highlight::{Highlighter, highlight};

const LINES: usize = 2_000;
const RUNS: usize = 5;

fn first_lines(text: &str) -> String {
    let mut out: String = text.lines().take(LINES).collect::<Vec<_>>().join("\n");
    out.push('\n');
    out
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() && !path.ends_with("target") {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn inputs() -> Vec<(&'static str, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let ts = std::env::var("PC_BENCH_TS").map_or_else(
        |_| crates.join("../../packages/ui/src/apps/pi-session-store.ts"),
        PathBuf::from,
    );
    let ts = std::fs::read_to_string(&ts).unwrap_or_else(|e| panic!("{}: {e}", ts.display()));
    let rs = match std::env::var("PC_BENCH_RS") {
        Ok(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}")),
        Err(_) => {
            let mut files = Vec::new();
            rust_sources(&crates, &mut files);
            let mut text = String::new();
            for f in files {
                text.push_str(&std::fs::read_to_string(f).unwrap_or_default());
                if text.lines().count() >= LINES {
                    break;
                }
            }
            text
        }
    };
    vec![("ts", first_lines(&ts)), ("rust", first_lines(&rs))]
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn ms_per_line(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3 / LINES as f64
}

#[test]
#[ignore = "benchmark"]
fn bench_highlight() {
    for (lang, code) in inputs() {
        assert_eq!(code.lines().count(), LINES, "{lang} input too short");
        // Cold: the grammar's regexes compile lazily on first use.
        let t = Instant::now();
        let cold = highlight(&code, Some(lang)).expect("known");
        let cold_t = t.elapsed();
        let mut parallel = Vec::new();
        let mut sequential = Vec::new();
        for _ in 0..RUNS {
            let t = Instant::now();
            std::hint::black_box(highlight(&code, Some(lang)));
            parallel.push(t.elapsed());
            let t = Instant::now();
            let mut h = Highlighter::new(lang).expect("known");
            let seq = h.lines(code.lines());
            sequential.push(t.elapsed());
            assert_eq!(seq, cold, "{lang}: parallel and sequential differ");
        }
        let (p, s) = (median(parallel), median(sequential));
        println!(
            "{lang}: {LINES} lines; cold {:.1} ms; highlight (parallel) {:.1} ms = {:.3} ms/line; \
             sequential {:.1} ms = {:.3} ms/line",
            cold_t.as_secs_f64() * 1e3,
            p.as_secs_f64() * 1e3,
            ms_per_line(p),
            s.as_secs_f64() * 1e3,
            ms_per_line(s),
        );
    }
}
