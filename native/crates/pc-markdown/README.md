# pc-markdown

Markdown for the native transcript: the streaming block split (`stream`), the render tree (`ast`)
and code highlighting (`highlight`). Pure Rust apart from Oniguruma (below); no GPUI.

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
| `tests/perf.rs` | The `#[ignore]` benchmark |

Only re-record goldens for an intended change:
`PC_BLESS=1 cargo test -p pc-markdown --test highlight_golden`.
