# pc-diff

The non-UI half of the native diff viewer (ticket N2.8). It parses `git diff` output into a
model, then lays that model out as a flat row list that a GPUI virtual list can paint directly:

- file headers that stay pinned at the top while their file scrolls (sticky headers)
- collapsed-context separators that expand on request
- unified or split (side-by-side) line rows
- intra-line change ranges
- lazily computed syntax highlighting

It has no GPUI dependency.

## What the web UI does

The React viewer (`packages/ui/src/components/views/PierreDiffViewer.tsx`) uses
**`@pierre/diffs` 1.3.0-beta.6** (Apache-2.0). That library uses **jsdiff 9.0.0** for intra-line
diffs and **Shiki** for highlighting. This crate re-implements their semantics from reading that
source; it copies no code. These are the settings and behaviours that matter.

### Data source
- The web UI fetches one file at a time with
  `GET /api/git/diff?directory=…&path=…&source=head|staged|unstaged&context=3`. The response is
  `{ "diff": "<git diff text>" }`.
- "Load full files" asks for `context=1000000` instead.
  - `fileDiffFromPatch` (`lib/diff/patchFileDiff.ts`) then sees a single hunk that starts at
    line 1.
  - It rebuilds the old and new files from that hunk and trims the patch back to 3 context
    lines.
  - The result carries the full contents, so the hidden context can be expanded.
  - Any other patch is parsed as is. It stays *partial*: the hidden lines aren't available, so
    nothing can be expanded.
- Image files use `/api/git/file-diff`. Binary patches show the placeholder "Content of this
  file cannot be viewed." (`BinaryDiffPlaceholder`).

### Layout
- The web UI's default layout is unified (`diffLayoutPreference: 'inline'`). Each file can switch
  to side-by-side.
- Line wrapping can be turned on or off. When wrapping is on, continuation lines hang indented
  by 4 characters.

### Options passed to Pierre
| Option | Value | Effect |
| --- | --- | --- |
| `hunkSeparators` | `'line-info-basic'` | A gap row reading "N unmodified lines" with expand buttons |
| `collapsedContextThreshold` | `0` | Every gap collapses, even a 1-line gap |
| `expansionLineCount` | `20` | Lines revealed per expand click |
| `lineDiffType` | `'none'` | **Intra-line highlighting is off** in the web UI, for performance |
| `diffIndicators` | `'classic'` | `+`/`-` markers |
| `disableFileHeader` | `true` | The page draws its own file header instead |
| `maxLineDiffLength` | `1000` | Becomes `0` for content over 500 KB |
| `tokenizeMaxLineLength` | `1000` | Becomes `1` for content over 500 KB, which disables highlighting |
| Virtual metrics | 24 px | Line height and separator height |

### File headers and large files
- Each file has a header that stays pinned at the top of the scroll area (`sticky top-0`,
  `min-h-9`, so 36 px) while its file scrolls past. The header shows:
  - the path
  - `+N` / `-N` counts
  - layout and wrap toggles
  - a menu
- A file with more than 500 changed lines (`LARGE_DIFF_CHANGED_LINES`) shows a placeholder until
  the user presses "Render anyway". It reads: "Large diff (N changed lines)".
- File actions (Stage, Revert) sit in their own row under the diff.

### Separators and expansion (`createSeparator`, `expandHunk`)
- If the gap is no larger than one expansion step, it gets a single button:
  - the first gap gets "down"
  - the trailing gap gets "up"
  - inner gaps get "both"
- If the gap is larger than one expansion step:
  - inner gaps get separate "up" and "down" buttons
  - the first gap has no "up" button and the trailing gap has no "down" button
  - every such gap also gets "Expand all" (shift-click does the same)
- "up" adds to `fromStart`, which reveals the top of the gap, just below the previous hunk.
- "down" adds to `fromEnd`, which reveals the bottom of the gap, just above the next hunk.
- Partial diffs still show "N unmodified lines" between hunks, but with no buttons and no
  trailing gap.

### Rows (`iterateOverDiff`)
- **Unified:** within each change group, all deletions come first, then all additions.
- **Split:** deletion *i* pairs with addition *i*. A group takes `max(deletions, additions)` rows,
  and the shorter side gets empty filler cells.
- **"No newline at end of file"** gets a row of its own:
  - unified: after the side's last line
  - split: after the hunk's last row
- Pierre's own counts can be checked against this model:
  - `unifiedLineCount` equals `FileDiff::unified_line_count_expanded`
  - `splitLineCount` equals `FileDiff::split_line_count_expanded`

### Intra-line ranges (when enabled)
- jsdiff's `diffWordsWithSpace` splits a line into these tokens:
  - `\r?\n`
  - runs of word characters (ASCII letters and digits, `_`, and Latin-1/Latin Extended letters)
  - runs of horizontal whitespace
  - any other single character
- `word-alt` (Pierre's default mode) joins a one-character unchanged gap into the surrounding
  change.
- The pair's last item never joins.
- Only lines paired in split layout get ranges.

### Highlighting (`renderDiffWithHighlighter`)
- With full contents, Pierre highlights both whole files.
- For a patch alone, it highlights each hunk's old lines and new lines as separate snippets
  ("buckets").
- The old side's language comes from `prevName ?? name`.

### What the web UI does not have
- whitespace options (ignore whitespace and similar)
- word-wrap-aware heights in the model (the DOM measures wrapped lines)

## Differences from the web UI

Most of these come from parsing more patch shapes. A few concern the view or highlighting.

- **Copies:** `copy from` / `copy to` become `CopiedPure` / `CopiedChanged`. Pierre reports them
  as renames.
- **Plain `diff -u` patches:**
  - When the old path starts `a/` and the new one `b/`, both prefixes are dropped. Pierre keeps
    them and reports a rename.
  - An old path of `/dev/null` means Added; a new path of `/dev/null` means Deleted.
- **Unusual paths:** git's C-style quoted paths are unquoted, and `diff --git` lines with spaces
  in the path are split at the midpoint.
- **Bare hunks and truncated hunks:**
  - A hunk with no file header parses as a file with an empty name. Pierre drops it, which is
    why the web UI prepends a header (`with_patch_header`).
  - A truncated hunk ends at the next `@@` or `diff --git` line.
- **Empty lines inside a hunk** are read as context lines whose leading space was stripped,
  but only while both sides still expect lines. Pierre skips them.
- **CRLF:** `\r` is stripped from line text and the file is flagged `crlf`.
- **"No newline" for a context line in unified layout:** this crate emits one row. Pierre emits
  two elements but counts them as one row.
- **Stale contents:** if the attached contents don't match the patch's trailing gap, the gap is
  clamped. Pierre throws.
- **Large inputs:** sides longer than `max_unit_lines` (default 200) are highlighted in chunks.
  Explained under Open questions.

## API

| Item | Purpose |
| --- | --- |
| `parse_patch(&str) -> Vec<FileDiff>` / `parse_patch_arc` | Parse a patch with any number of files. It never fails. Line text is `Text`, a slice of the shared patch buffer behind an `Arc`. |
| `FileDiff` | `id` (a stable FNV hash of the path, used to key view state), `name`, `prev_name`, `change: ChangeKind`, `mode` / `prev_mode`, object ids, `binary`, `hunks`, `old_lines` / `new_lines`, `is_partial`, `crlf`. Methods: `stats()`, `with_contents(old, new)` (makes gaps expandable), `trailing_range_size()`, `fingerprint()` |
| `Hunk`, `Group` | Header numbers, indices into the line arrays, `collapsed_before`, the "no newline" flags, and context/change groups |
| `DiffStats::total(files)` | Total files, additions and deletions |
| `patch::{file_diff_from_patch, complete_patch_contents, trim_patch_context, split_patch_into_hunks, extract_hunk_patch, is_binary_patch, with_patch_header}` | Ports of the web UI's patch helpers |
| `ViewState` / `FileViewState` | Per-file `collapsed`, `render_large`, `expanded` (gap index to `ExpandedRegion`) and `expand_all`. `expand(file, gap, ExpandDirection, n)` follows Pierre's `expandHunk`; use `n = u32::MAX` for "Expand all" |
| `BuildOptions` | `style` (`Unified` / `Split`), threshold, expansion step, large-diff limit, `file_headers`, and `RowMetrics`. `Default` matches the web UI |
| `DiffRows::build(&[FileDiff], &ViewState, &BuildOptions)` | The flat row list |
| `Row` | `key: RowKey` (stable across rebuilds and expansion), `file` index, `kind: RowKind` |
| `RowKind` | `FileHeader`, `Separator { gap, hidden, range, buttons }`, `Unified(UnifiedLine)`, `Split(SplitLine)`, `NoNewline { old, new }`, `Binary`, `LargeDiff { changed }` |
| `LineCell` | `kind`, `side`, `number`, `index`, `text`, `pair` (the partner line on the other side, for intra-line ranges), `hunk` |
| `DiffRows` layout queries | `offset_of`, `row_at_offset`, `visible_range`, `total_height`, all from a prefix-offset table in line units: lines 1, separators 1, headers 1.5, placeholders 4 |
| Sticky-header queries | `header_rows`, `sticky_header_at(row)` (O(log files)), and `sticky_header_at_offset(y)`, which also gives the offset by which the next file's header pushes the current one up |
| `find(&RowKey)` | Finds a row by key, for scroll anchoring. Builds a lazy hash index on first use |
| `IntralineCache::get(file, cell, LineDiffType) -> Option<Arc<LineRanges>>` | Byte ranges for each side, computed on demand. `line_ranges(old, new, ty, max)` does one pair without the cache. `LineDiffType::default()` is `None`, as in the web UI |
| `HighlightCache` | Highlight jobs and results; see below |
| `language_for_path` / `language_by_name` | Language ids for the highlighter |

### Highlighting flow
1. Call `HighlightCache::jobs_for(files, rows, visible_range, language_by_name)`. It returns
   `Send` jobs only for units the range touches that are neither cached nor already in flight,
   and marks them in flight.
2. Run `job.run()` on a background thread.
3. Pass the result to `insert` on the UI thread.
4. Paint with `spans(file, cell)`. It returns `None` while a unit is pending or plain.

A unit is one of:
- a whole side, when full contents are attached
- a chunk of `max_unit_lines` lines, when that side is long
- one hunk's lines on one side, for a patch alone

Files over 500 KB are never highlighted, and lines over 1000 characters get a single plain span.

### Wiring it into a GPUI virtual list
- Row heights are `Row::height(&metrics)` multiplied by the line height.
- Draw the sticky header from `sticky_header_at_offset`.
- After expanding a gap or switching layout, re-anchor the scroll position by finding the first
  visible row's key in the new rows with `DiffRows::find`.

## Performance

Measured in a release build on this machine:

```
cargo test -p pc-diff --release --test perf -- --ignored --nocapture
```

Test input: a 20,160-line, 608 KiB patch with 20 files and 80 hunks.

| Step | Median |
| --- | --- |
| Parse | 1.7–2.0 ms |
| Build unified rows (20,080 rows) | 1.4–2.1 ms |
| Build split rows | 1.7 ms |
| Rebuild after an expansion | 2.8 ms |
| Clone all 20,080 rows | 2.4 ms |
| 100,000 offset-plus-sticky-header queries | 13 ms |
| Intra-line ranges for 60 visible rows | 0.12 ms |
| Highlighting, TypeScript, after warm-up | about 1 ms per line |
| Highlighting, 2 chunks of 200 lines from a 9,000-line file | 0.42 s |
| Highlighting the same file unchunked | 18 s |

Parsing and building 20,000 lines takes about 4 ms in total, well under the 50 ms budget.

Raw syntect, measured separately on 1,000 lines with the pure-Rust `regex-fancy` backend that
pc-markdown uses:

| Language | Time |
| --- | --- |
| TypeScript | 0.87 s (0.9 ms per line) |
| Rust | 0.27 s |

## Tests

| File | Count | Covers |
| --- | --- | --- |
| `tests/patch_helpers.rs` | 13 | 7 ports of the web UI's diff unit tests, plus checks of `fileDiffFromPatch` and `trimPatchContext` behaviour |
| `tests/parse.rs` | 11 | The dev-server fixtures; renames, copies and mode changes; binary; "no newline"; CRLF; plain unified multi-file patches with `/dev/null`; quoted paths and paths with spaces; bare, truncated and junk hunks; ids |
| `tests/rows.rs` | 11 | Unified and split rows; pairing; the separator button matrix; expansion in every direction; threshold; partial diffs; "no newline" rows; placeholders and collapsed files; key stability; offsets and sticky queries |
| `tests/intraline.rs` | 7 | The word-alt, word and char modes; a parity table generated with jsdiff 9.0.0 under node; the cache |
| `tests/highlight.rs` | 6 | Per-hunk mapping on the billing fixture; whole-file state across a collapsed gap; visible-range-only jobs; unknown languages; long lines and large files; chunking |
| `tests/perf.rs` | 1 | The `#[ignore]` benchmark |

The 7 ported web UI tests:
- `patchFileDiff.test.ts`: 6 tests. For `extractHunkPatch`, the TS test's indices `-1` and `1.5`
  can't be expressed with `usize`.
- `diffFormatters.test.ts`: 3 tests. The binary and text cases are adapted to this model.

The fixtures in `tests/fixtures/` were captured read-only from
`GET http://127.0.0.1:3902/api/git/diff?directory=/root/pcdemo/repo&source=head` for:
- `billing.ts`: a modified file with two hunks and function context
- `retry.ts`: a new file
- `settings.ts`, captured twice: with `context=3`, and with full context in
  `settings-full.patch`

`pcdemo-head.patch` concatenates the three `context=3` patches.

## Open questions

- **Highlighter speed:** pc-markdown's syntect setup takes about 1 ms per TypeScript line.
  Options for pc-markdown:
  - the Oniguruma backend (`regex-onig`), which needs a C library
  - tree-sitter
  - a resumable API that exposes `ParseState`, so a side can be highlighted up to the visible
    line and continued later

  Until then, highlighting has to run off the UI thread, and big files highlight in 200-line
  chunks.
- **Intra-line ranges:** should the native viewer turn them on (Pierre's default `WordAlt`)?
  The web UI turned them off for DOM cost, which native rendering doesn't have. This crate
  defaults to `None` to match the web UI.
- **Wrapped lines:** with wrapping on, rows are taller than one line. The UI should measure
  wrapped heights and either replace the offsets table or keep a per-row override. This crate
  gives unwrapped estimates.
- **Diff cache:** `fileDiffFromPatch` keeps an LRU cache of 64 entries keyed by
  `(file, context, patch)`. That belongs in the app layer and isn't implemented here.
