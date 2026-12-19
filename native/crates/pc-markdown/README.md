# pc-markdown

Markdown for the native transcript: the streaming block split (`stream`), the render tree (`ast`),
its incremental re-parse (`incremental`) and code highlighting (`highlight`). Pure Rust apart from
Oniguruma (below); no GPUI.

## Incremental parse

`parse(text)` builds the whole `Vec<Block>` every time. While a message streams, that cost grows
with the message. `IncrementalParse` keeps the previous text and blocks. When the new text extends
the old one, it parses again only from a safe restart block. Its result always equals
`parse(new_text)`.

| API | Use |
| --- | --- |
| `IncrementalParse::new()` | One per streaming source (one per message part). |
| `update(text) -> &[Arc<Block>]` | Replace the text and return its blocks. Appends parse only the tail. Any other change parses everything. The same text returns the cached blocks. |
| `blocks()`, `text()` | The current result and its source. |
| `kept()` | Leading blocks the last update reused without parsing. |
| `parsed_from()` | Byte offset the last update parsed from (0 = full parse). |

Blocks are `Arc<Block>`. A kept block is the same `Arc` as before. So is a re-parsed block that
comes out equal to the block it replaces. Callers can test `Arc::ptr_eq` before `==` when they
diff blocks. `Inline::src` offsets in re-parsed blocks are shifted, so they are relative to the
whole text, as with `parse`.

### Restart rule

Appending text can only extend the last line, which has no line ending yet, and add lines after
it. Every earlier line keeps its content and its line ending. A trailing `\r` does not count as an
ending yet, because an appended `\n` would make it part of `\r\n`. CommonMark decides block
structure line by line. pulldown-cmark looks at most one line ahead: a table header needs a valid
delimiter row on the next line. So the update restarts at the **last top-level block that starts
before the last two lines**. In other words, its first line is followed by at least one more line
that has an ending.

- Everything before that block was closed by lines that have endings. With the one-line
  lookahead, those lines already decided the result.
- At that line, the parser holds no open containers, as at the start of a document. Parsing
  `text[start..]` alone gives the same blocks as the full parse, offset by `start`. The restart
  offset is always a line start, so tabs and indentation are measured the same way.
- Link reference definitions are global: a definition later in the text changes `[x]` links in
  earlier blocks, and the restarted tail would not see definitions in the kept head. When
  pulldown-cmark finds any definition, in the tail or in a full parse, `IncrementalParse` parses
  the whole text from then on. Footnotes are not enabled, so `[^1]:` is an ordinary definition.

Setext underlines, table delimiter rows, lazy continuation, loose lists, open fences and HTML
blocks only reshape blocks that are still open at the last line. Only the last top-level block can
be open. The margin of one line handles the lookahead. Restarting at the start of the last line
instead of the line before it fails. The tests found this case: in `x\n|-\n-|`, a table starts on
the line `|-`, which has an ending. Appending `-` turns the delimiter row into two columns, which
no longer match the header. The table then becomes part of the paragraph `x`.

The tests check the rule rather than assume it (`tests/incremental.rs`). With the restart moved
to the last line, to "always the last block", or with definitions ignored, they fail.

### Benchmark

The final text of the long recorded fixture (50,040 bytes, about 700 blocks) streamed in 20-byte
chunks: 2,502 updates. Release build, 8-core Linux machine with other load.

| | Total | p50 | p99 | Max |
| --- | --- | --- | --- | --- |
| `parse` per update | 822 ms | 331 µs | 708 µs | 978 µs |
| `IncrementalParse::update` | 26 ms | 10 µs | 32 µs | 53–326 µs |

An update still copies the text and compares it with the previous text. Both are linear in the
length, but they cost a few microseconds at this size. Run
`cargo test -p pc-markdown --release --test incremental -- --ignored --nocapture`.

## Highlighting

`highlight::highlight(code, lang)` returns one span list per line. Each span carries a `Token`
(an `--md-syntax-*` colour) and a font style. `classify` maps TextMate scopes to tokens using the
rules of the web UI's Shiki theme `pichamber-md`. Colours are resolved by the caller, so a theme
switch never re-tokenizes.

| API | Use |
| --- | --- |
| `highlight(code, lang)` | Blocking, whole snippet. Splits long inputs across threads; the output equals a sequential pass. |
| `highlight_async(code, lang)` | Non-blocking: cached result, or `None` while a background thread works. `set_waker` sets the redraw callback. |
| `Highlighter::new(lang)` | Resumable: `lines(iter)` / `line(str)` continue from the previous call, so a file fed in pieces gives the one-shot result with no seam errors. Not `Send`: create and use it on one thread. |
| `warm_up()` | Loads the grammars off the UI thread. |

`highlight` returns `None` for an unknown language or a grammar error. After a grammar error,
`Highlighter` returns plain spans and `failed()` is true.

### Engine and grammars

syntect runs on **Oniguruma** (`regex-onig`). The grammars come from two-face's **fancy-regex
dump** (`two-face/syntect-fancy`). When both regex features are on, syntect uses Oniguruma, and
two-face picks its dump from its own feature. The fancy dump is the grammar set the classify
rules were checked against. two-face's onig dump adds six grammars (ARM Assembly, JavaScript
(Babel), PowerShell, Regular Expressions (Elixir), Salt State, VimHelp). JavaScript (Babel) takes
over `.js` and the `source.js` scope that HTML `<script>` and Markdown fences embed. Its scopes
classify unlike Shiki: `import` is `keyword.operator.module.js`, which maps to Operator. Over a
1,170-file corpus of this repository, Oniguruma with the fancy dump gave the same spans as the old
fancy-regex build, file for file. The onig dump changed every `.js` file and every embedded
script. A unit test checks that Babel is absent.

Building Oniguruma: `onig_sys` compiles its bundled C sources with the `cc` crate. syntect turns
off `onig`'s default `generate` feature, so the build has no bindgen/libclang step. It needs no
cmake and does not use a system library, unless `RUSTONIG_SYSTEM_LIBONIG` or
`RUSTONIG_DYNAMIC_LIBONIG` is set. On Windows it copies the bundled `config.h.win64` and builds
with MSVC `cl.exe`, which `cc` finds the same way it does for `ring`. `ring` already compiles C
for the Windows build in `native-ci.yml`. bat and delta ship Windows MSVC builds with syntect on
Oniguruma.

### Parallel split

When a snippet has at least 512 lines and the machine has more than one core, `highlight` splits
it into up to 8 chunks. Each chunk is at least 256 lines. A chunk starts on an unindented line,
where a fresh parser is likely to be in the true state. A stretch with no such line joins the
chunk before it. Every chunk is highlighted in parallel from a fresh state, with a checkpoint
before each unindented line. The thread that holds the true state then continues into the next
chunk until its state equals a checkpoint. From that line the parser is in the same state on the
same input, so the rest of the speculative lines are taken as they are, and that chunk's thread
holds the true state for the next step. A chunk that never converges, for example inside one
large object literal or a comment that runs to the end, is highlighted in full by the catch-up.
So the result always equals a sequential pass, and the worst case costs about one sequential
pass. With Oniguruma, `ParseState` is not `Send`, so it never crosses threads. Threads compare
its `Debug` text instead, and states that hold regex captures are never treated as equal.

### Benchmarks

Release build on an 8-core Linux machine with other load. Times are medians of 5 runs over
2,000 lines. "Original" is the code before this change, measured in the same binary.

| Input | Original, fancy-regex | Rust-only changes, fancy-regex | Original on Oniguruma | Adopted (Oniguruma + changes), sequential | Adopted, `highlight` |
| --- | --- | --- | --- | --- | --- |
| `pi-session-store.ts`: one large nested store body | 1,890 ms (0.94 ms/line) | 1,840–1,880 ms | 340 ms | 310 ms | 305–320 ms (**5.9x**) |
| `protocol.ts`: top-level declarations | 1,010 ms (0.48 ms/line) | 263 ms | 190 ms | 173 ms | 37–42 ms (**~25x**) |
| Rust: this workspace's sources | 350–390 ms (0.18 ms/line) | 122–226 ms | 123 ms | 98 ms | 28–33 ms (**~12x**) |

The first highlight also compiles each regex lazily. Cold `pi-session-store.ts` took 2.8 s
before and takes about 0.38 s now.

The per-scope classify memo and the reused line buffer save about 7–20% of a sequential pass on Oniguruma.
Parsing is the rest of the time. In the Oniguruma profile, `match_at` and `forward_search`
account for about half of the samples.

Run `cargo test -p pc-markdown --release --test perf -- --ignored --nocapture`. Set `PC_BENCH_TS`
or `PC_BENCH_RS` to benchmark other files.

## Tests

| File | Covers |
| --- | --- |
| `src/highlight.rs` | Theme rules (TS, shell, comments); classify precedence; the grammar set; parallel convergence and non-convergence against a sequential pass; chunk seams |
| `tests/highlight_golden.rs` | 13 samples (ts, tsx, rust, python, bash, json, css, html, go, markdown, diff, yaml, toml) compared span by span with `.golden` files recorded by the original fancy-regex highlighter; `Highlighter` fed in chunks; the parallel path on 3,000-line inputs |
| `src/incremental.rs` | Line-ending scan; head blocks are shared after an append; definitions and edits parse in full |
| `tests/incremental.rs` | `IncrementalParse` equals `parse` after every update: recorded fixtures delta by delta (and char by char under 8 KB), the long fixture at two strides, 28 hand-written documents (setext, tables, lists, quotes, fences, HTML, CRLF and lone CR, unicode, tabs, definitions) at every char boundary and joined together, 4,000 random documents plus 40 long ones in random chunks, and 2,000 random edits/shrinks followed by more streaming. Kept blocks must be the same `Arc`. Also the `#[ignore]` streaming benchmark |
| `tests/perf.rs` | The `#[ignore]` highlighter benchmark |

Only re-record goldens for an intended change:
`PC_BLESS=1 cargo test -p pc-markdown --test highlight_golden`.
