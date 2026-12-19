//! Highlight output must not drift: every sample in `fixtures/highlight/` is compared span by span
//! with the recorded `.golden` file. The goldens were recorded with the original
//! fancy-regex + per-span `classify` highlighter, so they pin the engine switch and the faster
//! classification to identical output. Re-record (only for an intended change) with
//! `PC_BLESS=1 cargo test -p pc-markdown --test highlight_golden`.

use std::fmt::Write as _;
use std::path::Path;

use pc_markdown::highlight::{Highlighter, Span, highlight};

const SAMPLES: &[(&str, &str)] = &[
    ("sample.ts", "ts"),
    ("sample.tsx", "tsx"),
    ("sample.rs", "rust"),
    ("sample.py", "python"),
    ("sample.sh", "bash"),
    ("sample.json", "json"),
    ("sample.css", "css"),
    ("sample.html", "html"),
    ("sample.go", "go"),
    ("sample.md", "markdown"),
    ("sample.diff", "diff"),
    ("sample.yaml", "yaml"),
    ("sample.toml", "toml"),
];

fn render(lines: &[Vec<Span>]) -> String {
    let mut out = String::new();
    for (i, spans) in lines.iter().enumerate() {
        let _ = write!(out, "{i}:");
        for s in spans {
            let style = match (s.style.bold, s.style.italic) {
                (true, true) => "/bi",
                (true, false) => "/b",
                (false, true) => "/i",
                (false, false) => "",
            };
            let _ = write!(
                out,
                " {}..{}={:?}{style}",
                s.range.start, s.range.end, s.token
            );
        }
        out.push('\n');
    }
    out
}

fn dir() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/highlight"
    ))
}

#[test]
fn samples_match_the_recorded_output() {
    let bless = std::env::var_os("PC_BLESS").is_some();
    let mut failures = Vec::new();
    for (file, lang) in SAMPLES {
        let code = std::fs::read_to_string(dir().join(file)).expect("sample");
        let lines = highlight(&code, Some(lang)).unwrap_or_else(|| panic!("{lang} is known"));
        let got = render(&lines);
        let golden = dir().join(format!("{file}.golden"));
        if bless {
            std::fs::write(&golden, &got).expect("write golden");
            continue;
        }
        let want = std::fs::read_to_string(&golden).expect("golden");
        if got != want {
            let first = got
                .lines()
                .zip(want.lines())
                .find(|(g, w)| g != w)
                .map(|(g, w)| format!("\n  got:  {g}\n  want: {w}"))
                .unwrap_or_default();
            failures.push(format!("{file} ({lang}){first}"));
        }
    }
    assert!(failures.is_empty(), "drift in:\n{}", failures.join("\n"));
}

/// The resumable highlighter, fed in arbitrary chunks, matches the one-shot result.
#[test]
fn resumable_highlighter_matches_one_shot() {
    for (file, lang) in SAMPLES {
        let code = std::fs::read_to_string(dir().join(file)).expect("sample");
        let whole = highlight(&code, Some(lang)).expect("known");
        let lines: Vec<&str> = code
            .strip_suffix('\n')
            .unwrap_or(&code)
            .split('\n')
            .collect();
        for chunk in [1, 3, 7] {
            let mut h = Highlighter::new(lang).expect("known");
            let mut got = Vec::new();
            for part in lines.chunks(chunk) {
                got.extend(h.lines(part.iter().copied()));
            }
            assert_eq!(got, whole, "{file} in chunks of {chunk}");
        }
    }
}

/// Large inputs take the parallel path; it must equal the sequential highlighter exactly,
/// including across chunk seams that start inside comments, strings and templates.
#[test]
fn parallel_path_matches_sequential() {
    let mut big = String::new();
    for (file, lang) in SAMPLES {
        let code = std::fs::read_to_string(dir().join(file)).expect("sample");
        big.clear();
        // Repeat until well past the parallel threshold; the samples' multi-line strings and
        // comments make some seams land mid-construct.
        while big.lines().count() < 3_000 {
            big.push_str(&code);
        }
        let whole = highlight(&big, Some(lang)).expect("known");
        let mut h = Highlighter::new(lang).expect("known");
        let seq = h.lines(big.strip_suffix('\n').unwrap_or(&big).split('\n'));
        assert_eq!(whole, seq, "{file}");
    }
}
