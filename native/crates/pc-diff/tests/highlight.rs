use pc_diff::highlight::{Bucket, Token, language_by_name};
use pc_diff::{
    BuildOptions, DiffRows, FileDiff, HighlightCache, LineCell, RowKind, ViewState,
    language_for_path, parse_patch,
};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture")
}

fn cells(rows: &DiffRows) -> Vec<LineCell> {
    rows.rows
        .iter()
        .flat_map(|r| match &r.kind {
            RowKind::Unified(u) => vec![u.cell.clone()],
            RowKind::Split(s) => s.old.iter().chain(s.new.iter()).cloned().collect(),
            _ => vec![],
        })
        .collect()
}

fn token_at(cache: &HighlightCache, f: &FileDiff, c: &LineCell, word: &str) -> Option<Token> {
    let at = c.text.find(word)?;
    cache
        .spans(f, c)?
        .iter()
        .find(|s| s.range.contains(&at))
        .map(|s| s.token)
}

#[test]
fn patch_only_diffs_highlight_per_hunk_and_map_lines() {
    let files = parse_patch(&fixture("billing.patch"));
    let rows = DiffRows::build(&files, &ViewState::default(), &BuildOptions::default());
    let mut cache = HighlightCache::new();
    let jobs = cache.jobs_for(&files, &rows, 0..rows.len(), language_by_name);
    // Two hunks × two sides, minus hunk 1's old side: unified context rows paint the new side
    // and that hunk has no deletions.
    assert_eq!(jobs.len(), 3);
    // In flight: asking again yields nothing.
    assert!(
        cache
            .jobs_for(&files, &rows, 0..rows.len(), language_by_name)
            .is_empty()
    );
    for j in jobs {
        cache.insert(j.run());
    }
    let f = &files[0];
    let all = cells(&rows);
    let format_line = all
        .iter()
        .find(|c| c.text.starts_with("export function formatAmount"))
        .unwrap();
    assert_eq!(
        token_at(&cache, f, format_line, "export"),
        Some(Token::Keyword)
    );
    assert_eq!(
        token_at(&cache, f, format_line, "formatAmount"),
        Some(Token::Function)
    );
    let added = all
        .iter()
        .find(|c| c.text.contains("Intl.NumberFormat"))
        .unwrap();
    assert_eq!(token_at(&cache, f, added, "'en-US'"), Some(Token::String));
    // Every cell got spans that fit its text.
    for c in &all {
        let spans = cache.spans(f, c).expect("highlighted");
        assert!(spans.iter().all(|s| s.range.end <= c.text.len()));
    }
}

#[test]
fn full_contents_highlight_whole_files_so_state_carries_across_gaps() {
    let old = "/* start\n a\n b\n c\n end */\nlet x = 1;\n";
    let new = "/* start\n a\n B\n c\n end */\nlet x = 1;\n";
    let patch = "--- a/m.rs\n+++ b/m.rs\n@@ -3,1 +3,1 @@\n- b\n+ B\n";
    let f = parse_patch(patch).remove(0).with_contents(old, new);
    let files = std::slice::from_ref(&f);
    let rows = DiffRows::build(files, &ViewState::default(), &BuildOptions::default());
    let mut cache = HighlightCache::new();
    let jobs = cache.jobs_for(files, &rows, 0..rows.len(), language_by_name);
    assert_eq!(jobs.len(), 2);
    for j in jobs {
        cache.insert(j.run());
    }
    let all = cells(&rows);
    // Line 3 sits inside a block comment that opens on line 1 (hidden in a collapsed gap).
    let b = all.iter().find(|c| c.text == " B").unwrap();
    assert_eq!(token_at(&cache, &f, b, "B"), Some(Token::Comment));
}

#[test]
fn visible_range_only_and_plain_fallbacks() {
    let patch = "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-let a = 1\n+let a = 2\n\
                 diff --git a/b.unknownext b/b.unknownext\n--- a/b.unknownext\n+++ b/b.unknownext\n@@ -1 +1 @@\n-x\n+y\n";
    let files = parse_patch(patch);
    let rows = DiffRows::build(&files, &ViewState::default(), &BuildOptions::default());
    let mut cache = HighlightCache::new();
    // Rows 0..3 are file a only.
    let jobs = cache.jobs_for(&files, &rows, 0..3, language_by_name);
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j.key.file == files[0].id));
    for j in jobs {
        cache.insert(j.run());
    }
    cache.highlight_blocking(&files, &rows, 3..rows.len(), language_by_name);
    let all = cells(&rows);
    let y = all.iter().find(|c| c.text == "y").unwrap();
    assert!(
        cache.spans(&files[1], y).is_none(),
        "unknown language paints plain"
    );
    let a2 = all.iter().find(|c| c.text == "let a = 2").unwrap();
    assert!(cache.spans(&files[0], a2).is_some());
    cache.invalidate_file(files[0].id);
    assert!(cache.spans(&files[0], a2).is_none());
}

#[test]
fn long_lines_and_large_files_are_plain() {
    let long = format!("let s = \"{}\";", "x".repeat(1200));
    let patch =
        format!("--- a/l.js\n+++ b/l.js\n@@ -1,2 +1,2 @@\n-{long}\n+{long}2\n let y = 1;\n");
    let files = parse_patch(&patch);
    let rows = DiffRows::build(&files, &ViewState::default(), &BuildOptions::default());
    let mut cache = HighlightCache::new();
    cache.highlight_blocking(&files, &rows, 0..rows.len(), language_by_name);
    let all = cells(&rows);
    let c = all.iter().find(|c| c.text.len() > 1000).unwrap();
    let spans = cache.spans(&files[0], c).unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].range, 0..c.text.len());
    assert_eq!(spans[0].token, Token::Foreground);
    let y = all.iter().find(|c| c.text == "let y = 1;").unwrap();
    assert_eq!(token_at(&cache, &files[0], y, "let"), Some(Token::Keyword));

    let big: String = (0..30_000).map(|i| format!("let v{i} = {i};\n")).collect();
    let f = parse_patch("--- a/b.js\n+++ b/b.js\n@@ -1 +1 @@\n-let v0 = 0;\n+let v0 = 1;\n")
        .remove(0)
        .with_contents(&big, &big.replacen("= 0;", "= 1;", 1));
    let files = std::slice::from_ref(&f);
    let rows = DiffRows::build(files, &ViewState::default(), &BuildOptions::default());
    assert!(
        cache
            .jobs_for(files, &rows, 0..rows.len(), language_by_name)
            .is_empty()
    );
}

#[test]
fn long_full_sides_are_chunked() {
    let old: String = (1..=30).map(|i| format!("let v{i} = {i};\n")).collect();
    let new = old.replace("let v15 = 15;", "let v15 = 0;");
    let f = parse_patch("--- a/c.js\n+++ b/c.js\n@@ -15 +15 @@\n-let v15 = 15;\n+let v15 = 0;\n")
        .remove(0)
        .with_contents(&old, &new);
    let files = std::slice::from_ref(&f);
    let rows = DiffRows::build(files, &ViewState::default(), &BuildOptions::default());
    let mut cache = HighlightCache::new();
    cache.max_unit_lines = 10;
    let jobs = cache.jobs_for(files, &rows, 0..rows.len(), language_by_name);
    // Only the hunk is visible: old and new sides of chunk 1 (lines 11-20).
    assert_eq!(jobs.len(), 2);
    assert!(
        jobs.iter()
            .all(|j| j.key.bucket == Bucket::Chunk(1) && j.first_index == 10)
    );
    for j in jobs {
        cache.insert(j.run());
    }
    let all = cells(&rows);
    let c = all.iter().find(|c| c.text == "let v15 = 0;").unwrap();
    assert_eq!(token_at(&cache, &f, c, "let"), Some(Token::Keyword));
    assert_eq!(token_at(&cache, &f, c, "0"), Some(Token::Number));
}

#[test]
fn language_ids() {
    assert_eq!(language_for_path("src/a.ts").as_deref(), Some("ts"));
    assert_eq!(
        language_for_path("x/Dockerfile").as_deref(),
        Some("Dockerfile")
    );
    assert_eq!(language_for_path("Makefile").as_deref(), Some("make"));
    assert_eq!(language_for_path("README").as_deref(), None);
}
