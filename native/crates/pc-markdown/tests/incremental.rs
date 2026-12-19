//! `IncrementalParse` must equal a full `parse` after every update.
//!
//! - Recorded fixtures (`native/tools/fixtures/recorded/*.events.jsonl`): every streamed text fed
//!   delta by delta, and the short ones also char by char.
//! - Hand-written documents covering the constructs where later text reshapes earlier blocks,
//!   fed at every char boundary.
//! - Pseudo-random Markdown-ish documents streamed in random chunks, plus random edits.
//!
//! Benchmark (ignored): `cargo test -p pc-markdown --release --test incremental -- --ignored
//! --nocapture`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pc_markdown::{Block, IncrementalParse, parse};

fn recorded_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/recorded")
}

/// Every streamed text in a recording: `(name, deltas)` per part, in arrival order.
fn recorded_streams() -> Vec<(String, Vec<String>)> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(recorded_dir())
        .expect("recorded fixtures")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".events.jsonl"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no recorded fixtures");
    let mut out = Vec::new();
    for path in names {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        let mut order = Vec::new();
        let mut parts: HashMap<String, Vec<String>> = HashMap::new();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let outer: serde_json::Value = serde_json::from_str(line).unwrap();
            let ev: serde_json::Value =
                serde_json::from_str(outer["data"].as_str().unwrap()).unwrap();
            let name = ev["name"].as_str().unwrap_or("");
            if !name.ends_with(".delta") {
                continue;
            }
            let p = &ev["payload"];
            let Some(delta) = p["delta"].as_str() else {
                continue;
            };
            let key = p["partId"]
                .as_str()
                .or(p["messageId"].as_str())
                .unwrap_or("")
                .to_string();
            let key = format!("{file} {name} {key}");
            if !parts.contains_key(&key) {
                order.push(key.clone());
            }
            parts.entry(key).or_default().push(delta.to_string());
        }
        for key in order {
            let deltas = parts.remove(&key).unwrap();
            out.push((key, deltas));
        }
    }
    out
}

fn long_text() -> String {
    recorded_streams()
        .into_iter()
        .filter(|(k, _)| k.starts_with("long."))
        .max_by_key(|(_, d)| d.iter().map(String::len).sum::<usize>())
        .map(|(_, d)| d.concat())
        .expect("long fixture")
}

/// Feed `text` and check against a full parse; also check that kept blocks are shared.
fn step(p: &mut IncrementalParse, text: &str, ctx: &dyn Fn() -> String) {
    let before: Vec<Arc<Block>> = p.blocks().to_vec();
    let got: Vec<Block> = p.update(text).iter().map(|b| (**b).clone()).collect();
    let want = parse(text);
    if got != want {
        panic!(
            "mismatch ({}) after {} bytes, parsed from {}\ntext: {text:?}\ngot:  {got:#?}\nwant: {want:#?}",
            ctx(),
            text.len(),
            p.parsed_from()
        );
    }
    for (i, (old, new)) in before.iter().zip(p.blocks()).take(p.kept()).enumerate() {
        assert!(
            Arc::ptr_eq(old, new),
            "kept block {i} not shared ({})",
            ctx()
        );
    }
}

fn char_prefixes(text: &str) -> impl Iterator<Item = &str> {
    (0..=text.len())
        .filter(|i| text.is_char_boundary(*i))
        .map(move |i| &text[..i])
}

#[test]
fn recorded_fixtures_delta_by_delta() {
    for (name, deltas) in recorded_streams() {
        let mut p = IncrementalParse::new();
        let mut text = String::new();
        let mut reused = 0;
        for d in &deltas {
            text.push_str(d);
            step(&mut p, &text, &|| name.clone());
            reused += usize::from(p.kept() > 0);
        }
        if name.starts_with("long.") {
            assert!(
                reused * 10 > deltas.len() * 9,
                "{reused} of {}",
                deltas.len()
            );
        }
    }
}

#[test]
fn recorded_fixtures_char_by_char() {
    for (name, deltas) in recorded_streams() {
        let text = deltas.concat();
        // The long fixture is covered delta by delta and by a strided pass below.
        if text.len() > 8_000 {
            continue;
        }
        let mut p = IncrementalParse::new();
        for prefix in char_prefixes(&text) {
            step(&mut p, prefix, &|| name.clone());
        }
    }
}

#[test]
fn long_fixture_strided() {
    let text = long_text();
    // Odd strides land at every kind of position in lines and blocks.
    for stride in [37usize, 211] {
        let mut p = IncrementalParse::new();
        let mut end = 0;
        while end < text.len() {
            end = (end + stride).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            step(&mut p, &text[..end], &|| format!("long stride {stride}"));
        }
    }
}

const TRICKY: &[&str] = &[
    // Setext headings turn the paragraph above into a heading.
    "intro\n\nfoo\nbar\n===\n\nnext\n---\n\nafter\n- - -\n",
    "para\n-\n\npara two\n- item\n",
    // Tables: a delimiter row turns the previous line into a header, interrupting a paragraph.
    "lead line\n| a | b |\n|:--|--:|\n| 1 | 2 |\nlazy row\n\n| x |\n| - |\n\na|b\n-|-\n1|2\n\ntext\n",
    "| h1 | h2 |\n| --- | --- |\n| c | d |\n\n> | q |\n> |---|\n> | r |\n",
    // Lists: looseness changes when a blank line and another item follow; lazy continuation.
    "- one\n- two\nlazy\n\n- three\n\n  indented para\n\n* other\n+ plus\n\n1. a\n2. b\n\n3) c\n10. d\n",
    "- a\n\n\n- b\n  - nested\n\n    deep\n-\n\n  foo\n\nend\n",
    "1. first\n\n   ```\n   code in item\n   ```\n2. second\n\n     indented code in item\n",
    "- [ ] task\n- [x] done\n  - [X] nested\n\nnot a task [ ]\n",
    // Block quotes with lazy continuation and nesting.
    "> quote\nlazy line\n> > nested\n> back\n\n>\n> empty first\n\n> - list in quote\n> - two\ncontinued\n",
    // Fenced code: an open fence takes everything after it; tilde fences; longer closers.
    "before\n\n```rust\nfn main() {\n\n    let x = 1;\n}\n```\n\nafter\n\n~~~\n```\nnot closed by backticks\n~~~~\n\n````md\n```\ninner\n```\n````\n",
    "text\n```\nunclosed fence that runs to the end\n\n# not a heading\n- not a list\n",
    // Indented code cannot interrupt a paragraph.
    "para\n    still para\n\n    code\n\n\n    more code\nback\n",
    // HTML blocks of several kinds.
    "<div>\n*not emphasised*\n\n*emphasised*\n</div>\n\n<!-- comment\n\nstill comment -->\n\n<pre>\nraw\n\n</pre>\n\n<custom-tag>\npara?\n\n<?php echo 1; ?>\n\ntext <span>inline</span> <!-- c --> end\n",
    "para\n<custom>\nnot an html block\n\n<custom>\nhtml block 7\n\n<![CDATA[\nx\n]]>\n",
    // Thematic breaks vs list items vs setext.
    "***\n- - -\n___\n\npara\n***\nafter\n\n* * *\n",
    // Inline constructs spanning lines.
    "*emphasis\nacross lines* and `code\nspan` and [link\ntext](https://example.com)\n\n**unclosed strong\n\nnew para\n",
    "hard  \nbreak and\\\nbackslash break &amp; &#35; &copy; \\*escaped\\*\n\n<https://auto.link> www.example.com https://bare.link\n",
    // ATX headings with closing hashes, empty headings.
    "# H1 #\n## H2 ##   \n###\n#### H4\n####### not a heading\n#not heading\n",
    // CRLF and lone CR line endings.
    "# Title\r\n\r\npara one\r\nline two\r\n\r\n- a\r\n- b\r\n\r\n```\r\ncode\r\n```\r\n\r\n| a | b |\r\n|---|---|\r\n| 1 | 2 |\r\n",
    "para\rline\r\rnext\r- item\r\r```\rcode\r```\r\rheading\r===\r",
    "mixed\r\nending\n\rhere\r\n\nend",
    // Unicode.
    "# Ünïcödé 日本語\n\n段落 with **太字** and `コード` 🎉🎉\n\n- émoji 👍🏽 item\n- ζ\n\n| α | β |\n|---|---|\n| γ | δ |\n",
    // Tabs.
    "-\tTab item\n\n\tcode with tab\n\n>\tquote tab\n\n1.\tnum\n\n  \t mixed indent\n",
    // Reference definitions (always parsed in full) and footnote-looking text.
    "see [foo] and [bar][] and [baz][foo]\n\npara\n\n[foo]: https://a.b \"title\"\n[bar]:\n  /url\n\nmore [foo]\n",
    "note[^1] here\n\n[^1]: footnote text\n\n[not]: a def? yes\n",
    "> [quoted]: /def\n\n- [listed]: /def2\n\nuse [quoted] [listed]\n",
    // Math-looking and alert-looking text (GFM).
    "> [!NOTE]\n> alert body\n\n$x^2$ and $$y$$\n\n~~strike~~ ~single~\n",
    // Empty and whitespace-only documents.
    "\n\n\n   \n\t\n",
];

#[test]
fn tricky_documents_every_char() {
    for (i, doc) in TRICKY.iter().enumerate() {
        let mut p = IncrementalParse::new();
        for prefix in char_prefixes(doc) {
            step(&mut p, prefix, &|| format!("tricky {i}"));
        }
    }
}

/// Concatenations of the tricky documents, so constructs meet at block boundaries.
#[test]
fn tricky_documents_joined() {
    let joined: String = TRICKY
        .iter()
        .filter(|d| !d.contains("]:"))
        .copied()
        .collect();
    let mut p = IncrementalParse::new();
    for prefix in char_prefixes(&joined) {
        step(&mut p, prefix, &|| "joined".into());
    }
    // Without separators: one document's last line runs into the next one's first.
    let mut p = IncrementalParse::new();
    let tight: String = TRICKY.iter().map(|d| d.trim_end()).collect();
    for prefix in char_prefixes(&tight) {
        step(&mut p, prefix, &|| "tight".into());
    }
}

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

const WORDS: &[&str] = &[
    "alpha",
    "beta",
    "x",
    "**bold**",
    "*em*",
    "_u_",
    "`code`",
    "``a`b``",
    "~~del~~",
    "[link](u)",
    "[ref]",
    "[ref][]",
    "<span>",
    "</span>",
    "<!--",
    "-->",
    "&amp;",
    "\\*",
    "\\",
    "*",
    "**",
    "`",
    "|",
    "| a |",
    "日本",
    "🎉",
    "é",
    "<https://x.y>",
    "[",
    "]",
    "]:",
    "![img](p)",
    "$m$",
    "#",
];

const PREFIXES: &[&str] = &[
    "", "", "", "", "", "# ", "## ", "###### ", "- ", "* ", "+ ", "1. ", "2) ", "10. ", "> ",
    "> > ", ">", "  ", "   ", "    ", "\t", "  - ", "    - ", "- [ ] ", "- [x] ", "> - ", "- > ",
    "1. - ", "|",
];

const LINES: &[&str] = &[
    "",
    "",
    "",
    "===",
    "---",
    "-",
    "- - -",
    "***",
    "___",
    "```",
    "```rust",
    "~~~",
    "````",
    "|---|---|",
    "| --- | :-: |",
    "-|-",
    "|:--|",
    "<div>",
    "</div>",
    "<pre>",
    "</pre>",
    "<!-- c",
    "-->",
    "<custom-el>",
    "<?php",
    "?>",
    "[ref]: /url",
    "[ref]:",
    "  /url \"t\"",
    "-",
    "1.",
    ">",
    "  ",
    "    code",
];

/// A random Markdown-ish document: lines built from block prefixes, words and raw constructs.
fn random_doc(rng: &mut Rng, allow_refs: bool) -> String {
    let lines = 1 + rng.below(24);
    let mut out = String::new();
    for _ in 0..lines {
        if rng.chance(30) {
            let l = rng.pick(LINES);
            if !allow_refs && l.contains("]:") {
                continue;
            }
            out.push_str(rng.pick(&["", "", "", " ", "> ", "  ", "- "]));
            out.push_str(l);
        } else {
            out.push_str(rng.pick(PREFIXES));
            for w in 0..rng.below(7) {
                if w > 0 {
                    out.push(' ');
                }
                let word = rng.pick(WORDS);
                if !allow_refs && word.contains("]:") {
                    continue;
                }
                out.push_str(word);
            }
            if rng.chance(5) {
                out.push_str("  ");
            }
        }
        out.push_str(match rng.below(20) {
            0 => "\r\n",
            1 => "\r",
            _ => "\n",
        });
    }
    if rng.chance(30) {
        out.pop();
    }
    out
}

/// Stream `text` in random chunks; returns `(updates, updates that kept leading blocks)`.
fn stream_random(rng: &mut Rng, p: &mut IncrementalParse, text: &str, ctx: &str) -> (usize, usize) {
    let mut end = p.text().len().min(text.len());
    if !text.starts_with(p.text()) {
        end = 0;
    }
    let (mut n, mut reused) = (0, 0);
    while end < text.len() {
        let chunk = match rng.below(10) {
            0..=4 => 1 + rng.below(4),
            5..=8 => 1 + rng.below(24),
            _ => 1 + rng.below(120),
        };
        end = (end + chunk).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        step(p, &text[..end], &|| format!("{ctx}, chunk end {end}"));
        n += 1;
        reused += usize::from(p.kept() > 0);
    }
    (n, reused)
}

#[test]
fn random_documents_streamed_in_random_chunks() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut updates, mut reused) = (0, 0);
    for case in 0..4_000 {
        let doc = random_doc(&mut rng, case % 10 == 0);
        let mut p = IncrementalParse::new();
        let (n, r) = stream_random(&mut rng, &mut p, &doc, &format!("case {case}: {doc:?}"));
        updates += n;
        reused += r;
    }
    assert!(updates > 50_000, "{updates}");
    // The incremental path must actually run, not just the full-parse fallback.
    assert!(
        reused * 3 > updates,
        "{reused} of {updates} updates reused blocks"
    );
}

/// Many random documents concatenated: long streams where the restart point moves a lot.
#[test]
fn random_long_streams() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let (mut updates, mut reused) = (0, 0);
    for case in 0..40 {
        let mut doc = String::new();
        for _ in 0..30 {
            doc.push_str(&random_doc(&mut rng, false));
            if rng.chance(50) {
                doc.push('\n');
            }
        }
        let mut p = IncrementalParse::new();
        let (n, r) = stream_random(
            &mut rng,
            &mut p,
            &doc,
            &format!("long case {case}: {doc:?}"),
        );
        updates += n;
        reused += r;
    }
    // Open fences and HTML blocks make some documents one block; most updates still reuse.
    assert!(
        reused * 2 > updates,
        "{reused} of {updates} updates reused blocks"
    );
}

#[test]
fn non_append_updates_fall_back() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for case in 0..2_000 {
        let doc = random_doc(&mut rng, false);
        let mut p = IncrementalParse::new();
        let cut = rng.below(doc.len() + 1);
        let cut = (0..=cut).rev().find(|i| doc.is_char_boundary(*i)).unwrap();
        stream_random(&mut rng, &mut p, &doc[..cut], &format!("edit case {case}"));
        // Edit: shrink, replace a middle range, or insert in the middle.
        let mut edited = p.text().to_string();
        match rng.below(3) {
            0 => {
                let n = rng.below(edited.len() + 1);
                let n = (0..=n).rev().find(|i| edited.is_char_boundary(*i)).unwrap();
                edited.truncate(n);
            }
            1 if !edited.is_empty() => {
                let a = rng.below(edited.len());
                let a = (0..=a).rev().find(|i| edited.is_char_boundary(*i)).unwrap();
                let b = (a + 1 + rng.below(8)).min(edited.len());
                let b = (b..=edited.len())
                    .find(|i| edited.is_char_boundary(*i))
                    .unwrap();
                edited.replace_range(a..b, rng.pick(WORDS));
            }
            _ => {
                let a = rng.below(edited.len() + 1);
                let a = (0..=a).rev().find(|i| edited.is_char_boundary(*i)).unwrap();
                edited.insert_str(a, rng.pick(&["\n", "x", "- ", "```\n", "\n\n", "# "]));
            }
        }
        step(&mut p, &edited, &|| format!("edit case {case}: {edited:?}"));
        // And keep streaming after the edit.
        let more = format!("{edited}{}", random_doc(&mut rng, false));
        stream_random(&mut rng, &mut p, &more, &format!("after edit {case}"));
    }
}

#[test]
fn repeated_text_is_a_no_op() {
    let mut p = IncrementalParse::new();
    let a: Vec<_> = p.update("# a\n\nb\n").to_vec();
    let b: Vec<_> = p.update("# a\n\nb\n").to_vec();
    assert!(a.iter().zip(&b).all(|(x, y)| Arc::ptr_eq(x, y)));
    assert_eq!(p.kept(), 2);
    assert!(p.update("").is_empty());
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i]
}

#[test]
#[ignore = "benchmark; run with --release --ignored --nocapture"]
fn bench_stream_long_fixture() {
    let text = long_text();
    let mut ends = Vec::new();
    let mut end = 0;
    while end < text.len() {
        end = (end + 20).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        ends.push(end);
    }
    let report = |label: &str, mut times: Vec<Duration>| {
        let total: Duration = times.iter().sum();
        times.sort();
        println!(
            "{label:<12} {} updates  total {:>9.1} ms  p50 {:>8.1} us  p99 {:>8.1} us  max {:>8.1} us",
            times.len(),
            total.as_secs_f64() * 1e3,
            percentile(&times, 0.5).as_secs_f64() * 1e6,
            percentile(&times, 0.99).as_secs_f64() * 1e6,
            times.last().unwrap().as_secs_f64() * 1e6,
        );
    };
    println!("long fixture: {} bytes, 20-byte chunks", text.len());
    for _ in 0..2 {
        let mut full = Vec::with_capacity(ends.len());
        for &e in &ends {
            let t = Instant::now();
            let blocks = parse(&text[..e]);
            full.push(t.elapsed());
            std::hint::black_box(blocks);
        }
        report("full parse", full);

        let mut inc = Vec::with_capacity(ends.len());
        let mut p = IncrementalParse::new();
        for &e in &ends {
            let t = Instant::now();
            std::hint::black_box(p.update(&text[..e]).len());
            inc.push(t.elapsed());
        }
        report("incremental", inc);
    }
}
