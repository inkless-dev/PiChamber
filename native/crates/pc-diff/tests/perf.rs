//! Micro benchmark (no criterion). Run with:
//! `cargo test -p pc-diff --release --test perf -- --ignored --nocapture`

use std::time::Instant;

use pc_diff::highlight::language_by_name;
use pc_diff::{
    BuildOptions, DiffRows, DiffStyle, ExpandDirection, HighlightCache, IntralineCache,
    LineDiffType, RowKind, ViewState, parse_patch,
};

/// ~20k diff lines over 20 files: 1000-line hunk bodies mixing context and changes.
fn big_patch() -> String {
    let mut s = String::new();
    for f in 0..20 {
        s.push_str(&format!(
            "diff --git a/src/file{f}.ts b/src/file{f}.ts\nindex 1234567..89abcde 100644\n--- a/src/file{f}.ts\n+++ b/src/file{f}.ts\n"
        ));
        let mut start = 1;
        for h in 0..4 {
            // 250 lines per hunk: 150 context, 50 deletions, 50 additions.
            s.push_str(&format!(
                "@@ -{start},200 +{start},200 @@ export function f{h}() {{\n"
            ));
            for i in 0..50 {
                s.push_str(&format!("   const keep{i} = compute({i}, \"ctx\");\n"));
                s.push_str(&format!("-  const value{i} = oldCall({i});\n"));
                s.push_str(&format!("+  const value{i} = newCall({i}, extra);\n"));
                s.push_str(&format!("   return keep{i} + value{i};\n"));
                s.push_str("   // comment line\n");
            }
            start += 400;
        }
    }
    s
}

#[test]
#[ignore]
fn bench_parse_and_build() {
    let patch = big_patch();
    let lines = patch.lines().count();
    let runs = 20;
    let mut parse_t = Vec::new();
    let mut unified_t = Vec::new();
    let mut split_t = Vec::new();
    let mut files = Vec::new();
    for _ in 0..runs {
        let t = Instant::now();
        files = parse_patch(&patch);
        parse_t.push(t.elapsed());
        let t = Instant::now();
        let rows = DiffRows::build(&files, &ViewState::default(), &BuildOptions::default());
        unified_t.push(t.elapsed());
        std::hint::black_box(&rows);
        let t = Instant::now();
        let rows = DiffRows::build(
            &files,
            &ViewState::default(),
            &BuildOptions {
                style: DiffStyle::Split,
                ..BuildOptions::default()
            },
        );
        split_t.push(t.elapsed());
        std::hint::black_box(&rows);
    }
    let med = |v: &mut Vec<std::time::Duration>| {
        v.sort();
        v[v.len() / 2]
    };
    let opts = BuildOptions {
        large_diff_changed_lines: None,
        ..BuildOptions::default()
    };
    let rows = DiffRows::build(&files, &ViewState::default(), &opts);
    println!(
        "patch: {lines} lines, {} KiB, {} files, {} unified rows",
        patch.len() / 1024,
        files.len(),
        rows.len()
    );
    println!("parse          median {:?}", med(&mut parse_t));
    println!("build unified  median {:?}", med(&mut unified_t));
    println!("build split    median {:?}", med(&mut split_t));

    // Without the large-diff placeholder (every line becomes a row).
    let t = Instant::now();
    let rows = DiffRows::build(&files, &ViewState::default(), &opts);
    println!(
        "build unified, all rows: {:?} ({} rows)",
        t.elapsed(),
        rows.len()
    );

    // Clone the whole row list (Arc'd text).
    let t = Instant::now();
    let cloned = rows.rows.clone();
    println!("clone {} rows: {:?}", cloned.len(), t.elapsed());

    // Expansion rebuild (partial diffs ignore it, but the rebuild cost is the point).
    let mut state = ViewState::default();
    state.expand(files[0].id, 1, ExpandDirection::Both, 20);
    let t = Instant::now();
    let rows2 = DiffRows::build(&files, &state, &opts);
    println!("rebuild after expand: {:?}", t.elapsed());

    // Queries.
    let t = Instant::now();
    let mut acc = 0usize;
    for i in 0..100_000 {
        let y = (i as f32 * 1.37) % rows2.total_height();
        acc += rows2.sticky_header_at_offset(y).map_or(0, |s| s.row);
        acc += rows2.row_at_offset(y);
    }
    std::hint::black_box(acc);
    println!("100k offset+sticky queries: {:?}", t.elapsed());

    // Visible-window work: intra-line for 60 rows, highlight jobs for that window.
    let window = 5000..5060;
    let t = Instant::now();
    let mut ic = IntralineCache::new();
    for r in &rows2.rows[window.clone()] {
        if let RowKind::Unified(u) = &r.kind {
            std::hint::black_box(ic.get(&files[r.file as usize], &u.cell, LineDiffType::WordAlt));
        }
    }
    println!("intra-line for 60 visible rows: {:?}", t.elapsed());
    let t = Instant::now();
    pc_markdown::highlight::warm_up();
    println!(
        "highlighter warm-up (grammar load, once per process): {:?}",
        t.elapsed()
    );
    let mut hc = HighlightCache::new();
    let t = Instant::now();
    let jobs = hc.jobs_for(&files, &rows2, window, language_by_name);
    let n = jobs.len();
    for j in jobs {
        hc.insert(j.run());
    }
    println!(
        "highlight {n} hunk-side units for the window (first TS use): {:?}",
        t.elapsed()
    );
    let mut hc = HighlightCache::new();
    let jobs = hc.jobs_for(&files, &rows2, 9000..9060, language_by_name);
    let n = jobs.len();
    let t = Instant::now();
    for j in jobs {
        hc.insert(j.run());
    }
    println!(
        "highlight {n} hunk-side units for another window (warm): {:?}",
        t.elapsed()
    );

    // Full contents: sides over `max_unit_lines` are tokenized in chunks, so the first paint of
    // a 9k-line file only pays for the chunks the window touches (off-thread). 9k lines keeps it
    // under the 500 KB plain-text cut-off.
    let old: String = (0..9_000)
        .map(|i| format!("export const v{i}: number = compute({i}, \"s\"); // c\n"))
        .collect();
    let new = old.replacen("compute(5000,", "compute2(5000,", 1);
    let t = Instant::now();
    let f = parse_patch(
        "--- a/big.ts\n+++ b/big.ts\n@@ -5001 +5001 @@\n-export const v5000: number = compute(5000, \"s\"); // c\n+export const v5000: number = compute2(5000, \"s\"); // c\n",
    )
    .remove(0)
    .with_contents(&old, &new);
    println!("attach 2 x 9k-line contents: {:?}", t.elapsed());
    let files = std::slice::from_ref(&f);
    let rows = DiffRows::build(files, &ViewState::default(), &BuildOptions::default());
    let mut hc = HighlightCache::new();
    let jobs = hc.jobs_for(files, &rows, 0..rows.len(), language_by_name);
    let n = jobs.len();
    let t = Instant::now();
    for j in jobs {
        hc.insert(j.run());
    }
    println!(
        "highlight {n} chunk units (<= {} lines each) of a 9k-line file: {:?}",
        pc_diff::highlight::DEFAULT_MAX_UNIT_LINES,
        t.elapsed()
    );
    let mut hc = HighlightCache::new();
    hc.max_unit_lines = u32::MAX;
    let jobs = hc.jobs_for(files, &rows, 0..rows.len(), language_by_name);
    let n = jobs.len();
    let t = Instant::now();
    for j in jobs {
        hc.insert(j.run());
    }
    println!(
        "highlight {n} whole-file sides of 9k lines (unchunked): {:?}",
        t.elapsed()
    );
}
