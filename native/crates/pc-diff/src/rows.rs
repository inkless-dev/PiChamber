//! Flat, virtualizable row list for one or more files: file headers, hunk separators with
//! expansion, unified or split line rows, "no newline" rows and placeholders. Mirrors Pierre's
//! `iterateOverDiff` + `DiffHunksRenderer` with the web UI's options (README).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::model::{FileDiff, Group, Hunk, Side};
use crate::text::Text;

/// Pierre's `diffStyle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum DiffStyle {
    /// One column (the web UI's default layout, "inline").
    #[default]
    Unified,
    /// Side by side.
    Split,
}

/// Row heights in line units (multiply by the line height in pixels). The web UI uses 24 px
/// lines, 24 px separators and a 36 px (`min-h-9`) sticky file header.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowMetrics {
    pub line: f32,
    pub separator: f32,
    pub file_header: f32,
    /// Binary / large-diff placeholders.
    pub placeholder: f32,
}

impl Default for RowMetrics {
    fn default() -> Self {
        Self {
            line: 1.0,
            separator: 1.0,
            file_header: 1.5,
            placeholder: 4.0,
        }
    }
}

/// Builder options; [`Default`] is the web UI's configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildOptions {
    pub style: DiffStyle,
    /// Gaps of at most this many lines render expanded (`collapsedContextThreshold`, web: 0).
    pub collapsed_context_threshold: u32,
    /// Lines revealed per expand click (`expansionLineCount`, web: 20).
    pub expansion_line_count: u32,
    /// Files with more changed lines show a placeholder until "Render anyway"
    /// (`LARGE_DIFF_CHANGED_LINES`, web: 500). `None` disables it.
    pub large_diff_changed_lines: Option<u32>,
    /// Emit a header row per file (the web UI's sticky `MultiFileDiffEntry` header).
    pub file_headers: bool,
    pub metrics: RowMetrics,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            style: DiffStyle::Unified,
            collapsed_context_threshold: 0,
            expansion_line_count: 20,
            large_diff_changed_lines: Some(500),
            file_headers: true,
            metrics: RowMetrics::default(),
        }
    }
}

/// Lines revealed at each end of a collapsed gap (Pierre's `HunkExpansionRegion`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExpandedRegion {
    /// Lines shown from the top of the gap (just below the previous hunk).
    pub from_start: u32,
    /// Lines shown from the bottom of the gap (just above the next hunk).
    pub from_end: u32,
}

/// Which way an expand button reveals lines. Pierre's names: `Up` grows `from_start` (the
/// trailing gap's button), `Down` grows `from_end` (the first gap's button).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandDirection {
    Up,
    Down,
    Both,
}

/// Per-file UI state, keyed by [`FileDiff::id`] so it survives re-parsing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileViewState {
    /// Header only (the web UI's collapsed `MultiFileDiffEntry`).
    pub collapsed: bool,
    /// "Render anyway" pressed on the large-diff placeholder.
    pub render_large: bool,
    /// Gap index → revealed lines. Gap `i` precedes hunk `i`; gap `hunks.len()` trails the last.
    pub expanded: HashMap<u32, ExpandedRegion>,
    /// Pierre's `expandUnchanged`.
    pub expand_all: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    pub files: HashMap<u64, FileViewState>,
}

impl ViewState {
    pub fn file(&self, id: u64) -> Option<&FileViewState> {
        self.files.get(&id)
    }
    pub fn file_mut(&mut self, id: u64) -> &mut FileViewState {
        self.files.entry(id).or_default()
    }
    /// Pierre's `expandHunk(index, direction, count)`. `count = u32::MAX` is "Expand all".
    pub fn expand(&mut self, file: u64, gap: u32, dir: ExpandDirection, count: u32) {
        let r = self.file_mut(file).expanded.entry(gap).or_default();
        if matches!(dir, ExpandDirection::Up | ExpandDirection::Both) {
            r.from_start = r.from_start.saturating_add(count);
        }
        if matches!(dir, ExpandDirection::Down | ExpandDirection::Both) {
            r.from_end = r.from_end.saturating_add(count);
        }
    }
    pub fn expand_gap_fully(&mut self, file: u64, gap: u32) {
        self.expand(file, gap, ExpandDirection::Both, u32::MAX);
    }
    pub fn toggle_collapsed(&mut self, file: u64) {
        let f = self.file_mut(file);
        f.collapsed = !f.collapsed;
    }
}

/// How a line is drawn (Pierre's line types).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    /// Context revealed from a collapsed gap.
    ContextExpanded,
    Deletion,
    Addition,
}

/// One side of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineCell {
    pub kind: LineKind,
    pub side: Side,
    /// 1-based line number on this side.
    pub number: u32,
    /// Index into [`FileDiff::lines`] for this side.
    pub index: u32,
    pub text: Text,
    /// For a changed line paired with one on the other side (same split row), the partner's
    /// index on its side: the input to intra-line ranges.
    pub pair: Option<u32>,
    /// Hunk the line belongs to (for gap lines, the hunk after the gap; `hunks.len()` for the
    /// trailing gap).
    pub hunk: u32,
}

/// A unified row: context lines carry both numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedLine {
    pub cell: LineCell,
    /// The other side's number for context lines.
    pub other_number: Option<u32>,
}

impl UnifiedLine {
    pub fn old_number(&self) -> Option<u32> {
        match self.cell.side {
            Side::Old => Some(self.cell.number),
            Side::New => self.other_number,
        }
    }
    pub fn new_number(&self) -> Option<u32> {
        match self.cell.side {
            Side::New => Some(self.cell.number),
            Side::Old => self.other_number,
        }
    }
}

/// A side-by-side row; `None` is an empty filler cell.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitLine {
    pub old: Option<LineCell>,
    pub new: Option<LineCell>,
}

/// Buttons on a collapsed-gap separator (Pierre's `createSeparator` for `line-info-basic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpandButtons {
    /// Reveal from the top of the gap ([`ExpandDirection::Up`]).
    pub up: bool,
    /// Reveal from the bottom of the gap ([`ExpandDirection::Down`]).
    pub down: bool,
    /// One button for both ends (an inner gap no larger than the expansion step).
    pub both: bool,
    /// "Expand all" (the gap is larger than the expansion step).
    pub all: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Separator {
    /// Gap index for [`ViewState::expand`].
    pub gap: u32,
    /// Lines still hidden.
    pub hidden: u32,
    /// The whole gap.
    pub range: u32,
    /// `None` for partial diffs (nothing to reveal).
    pub buttons: Option<ExpandButtons>,
}

impl Separator {
    /// "N unmodified lines" (Pierre's `getModifiedLinesString`).
    pub fn label(&self) -> String {
        unmodified_lines_label(self.hidden)
    }
}

pub fn unmodified_lines_label(n: u32) -> String {
    format!("{n} unmodified line{}", if n == 1 { "" } else { "s" })
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    FileHeader,
    Separator(Separator),
    Unified(UnifiedLine),
    Split(SplitLine),
    /// "No newline at end of file" under a side's last line. Unified rows set one side (both for
    /// context); split rows set the sides that apply.
    NoNewline {
        old: bool,
        new: bool,
    },
    /// "Content of this file cannot be viewed."
    Binary,
    /// "Large diff (N changed lines)" with "Render anyway".
    LargeDiff {
        changed: u32,
    },
}

/// Stable identity of a row across rebuilds (expansion, style switch keeps file/line keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RowKey {
    pub file: u64,
    pub tag: u8,
    pub a: u32,
    pub b: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: RowKey,
    /// Index of the file in the slice passed to [`DiffRows::build`].
    pub file: u32,
    pub kind: RowKind,
}

impl Row {
    pub fn height(&self, m: &RowMetrics) -> f32 {
        match self.kind {
            RowKind::FileHeader => m.file_header,
            RowKind::Separator(_) => m.separator,
            RowKind::Binary | RowKind::LargeDiff { .. } => m.placeholder,
            _ => m.line,
        }
    }
}

/// The sticky header at a scroll position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickyHeader {
    pub row: usize,
    /// Vertical offset (≤ 0) when the next file's header is pushing this one up.
    pub offset: f32,
}

/// Rows plus layout: prefix offsets for O(log n) position queries and the header index.
#[derive(Clone, Debug, Default)]
pub struct DiffRows {
    pub rows: Vec<Row>,
    /// `offsets[i]` is the top of row `i`; `offsets[rows.len()]` is the total height.
    offsets: Vec<f32>,
    headers: Vec<u32>,
    header_height: f32,
    keys: OnceLock<HashMap<RowKey, u32>>,
}

impl DiffRows {
    pub fn build(files: &[FileDiff], state: &ViewState, opts: &BuildOptions) -> Self {
        let estimate: usize = files
            .iter()
            .map(|f| f.unified_line_count() as usize + 2 * f.hunks.len() + 2)
            .sum();
        let mut rows = Vec::with_capacity(estimate);
        for (i, f) in files.iter().enumerate() {
            build_file(&mut rows, i as u32, f, state.file(f.id), opts);
        }
        Self::from_rows(rows, &opts.metrics)
    }

    pub fn from_rows(rows: Vec<Row>, m: &RowMetrics) -> Self {
        let mut offsets = Vec::with_capacity(rows.len() + 1);
        let mut headers = Vec::new();
        let mut y = 0.0f32;
        for (i, r) in rows.iter().enumerate() {
            offsets.push(y);
            y += r.height(m);
            if matches!(r.kind, RowKind::FileHeader) {
                headers.push(i as u32);
            }
        }
        offsets.push(y);
        Self {
            rows,
            offsets,
            headers,
            header_height: m.file_header,
            keys: OnceLock::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn total_height(&self) -> f32 {
        self.offsets.last().copied().unwrap_or(0.0)
    }
    /// Top of row `i` (`i == len()` gives the total height).
    pub fn offset_of(&self, i: usize) -> f32 {
        self.offsets[i.min(self.rows.len())]
    }
    /// The row covering `y` (clamped).
    pub fn row_at_offset(&self, y: f32) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let i = self.offsets[..self.rows.len()].partition_point(|&o| o <= y);
        i.saturating_sub(1)
    }
    /// Rows intersecting `[top, bottom)`.
    pub fn visible_range(&self, top: f32, bottom: f32) -> std::ops::Range<usize> {
        if self.rows.is_empty() {
            return 0..0;
        }
        let start = self.row_at_offset(top);
        let end = self.offsets[..self.rows.len()].partition_point(|&o| o < bottom);
        start..end.max(start)
    }
    /// Header row indices, ascending.
    pub fn header_rows(&self) -> &[u32] {
        &self.headers
    }
    /// The header of the file containing row `row` (the header that is sticky while `row` is the
    /// first visible row). O(log files).
    pub fn sticky_header_at(&self, row: usize) -> Option<usize> {
        let i = self.headers.partition_point(|&h| h as usize <= row);
        (i > 0).then(|| self.headers[i - 1] as usize)
    }
    /// Sticky header for scroll position `y`, pushed up by the next header as it arrives.
    pub fn sticky_header_at_offset(&self, y: f32) -> Option<StickyHeader> {
        let row = self.sticky_header_at(self.row_at_offset(y))?;
        let k = self.headers.partition_point(|&h| h as usize <= row);
        let offset = match self.headers.get(k) {
            Some(&next) => (self.offsets[next as usize] - y - self.header_height).min(0.0),
            None => 0.0,
        };
        Some(StickyHeader { row, offset })
    }
    /// Index of a row by key, for scroll anchoring across rebuilds.
    pub fn find(&self, key: &RowKey) -> Option<usize> {
        self.keys
            .get_or_init(|| {
                self.rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (r.key, i as u32))
                    .collect()
            })
            .get(key)
            .map(|&i| i as usize)
    }
}

const TAG_HEADER: u8 = 0;
const TAG_SEPARATOR: u8 = 1;
const TAG_CONTEXT: u8 = 2;
const TAG_DELETION: u8 = 3;
const TAG_ADDITION: u8 = 4;
const TAG_SPLIT: u8 = 5;
const TAG_NO_NEWLINE: u8 = 6;
const TAG_BINARY: u8 = 7;
const TAG_LARGE: u8 = 8;

struct Region {
    from_start: u32,
    from_end: u32,
    hidden: u32,
}

/// Pierre's `getExpandedRegion`.
fn leading_region(
    partial: bool,
    range: u32,
    r: Option<&ExpandedRegion>,
    all: bool,
    threshold: u32,
) -> Region {
    if range == 0 || partial {
        return Region {
            from_start: 0,
            from_end: 0,
            hidden: range,
        };
    }
    if all || range <= threshold {
        return Region {
            from_start: range,
            from_end: 0,
            hidden: 0,
        };
    }
    let fs = r.map_or(0, |r| r.from_start).min(range);
    let fe = r.map_or(0, |r| r.from_end).min(range);
    if fs.saturating_add(fe) >= range {
        return Region {
            from_start: range,
            from_end: 0,
            hidden: 0,
        };
    }
    Region {
        from_start: fs,
        from_end: fe,
        hidden: range - fs - fe,
    }
}

struct Ctx<'a> {
    rows: &'a mut Vec<Row>,
    file: &'a FileDiff,
    fi: u32,
    style: DiffStyle,
}

impl Ctx<'_> {
    fn push(&mut self, tag: u8, a: u32, b: u32, kind: RowKind) {
        self.rows.push(Row {
            key: RowKey {
                file: self.file.id,
                tag,
                a,
                b,
            },
            file: self.fi,
            kind,
        });
    }

    fn cell(&self, side: Side, kind: LineKind, index: u32, number: u32, hunk: u32) -> LineCell {
        let text = self
            .file
            .lines(side)
            .get(index as usize)
            .cloned()
            .unwrap_or_default();
        LineCell {
            kind,
            side,
            number,
            index,
            text,
            pair: None,
            hunk,
        }
    }

    /// A context line at the given indices/numbers.
    fn context(&mut self, kind: LineKind, oi: u32, ni: u32, on: u32, nn: u32, hunk: u32) {
        let old = self.cell(Side::Old, kind, oi, on, hunk);
        let new = self.cell(Side::New, kind, ni, nn, hunk);
        match self.style {
            DiffStyle::Unified => {
                // Pierre draws context from the new side, numbered with the new line.
                self.push(
                    TAG_CONTEXT,
                    oi,
                    ni,
                    RowKind::Unified(UnifiedLine {
                        cell: new,
                        other_number: Some(on),
                    }),
                );
            }
            DiffStyle::Split => self.push(
                TAG_SPLIT,
                oi + 1,
                ni + 1,
                RowKind::Split(SplitLine {
                    old: Some(old),
                    new: Some(new),
                }),
            ),
        }
    }

    fn separator(&mut self, gap: u32, hidden: u32, range: u32, first: bool, last: bool, step: u32) {
        if hidden == 0 {
            return;
        }
        let buttons = (!self.file.is_partial).then(|| {
            let chunked = range > step;
            if chunked {
                ExpandButtons {
                    up: !first,
                    down: !last,
                    both: false,
                    all: true,
                }
            } else {
                ExpandButtons {
                    up: last && !first,
                    down: first,
                    both: !first && !last,
                    all: false,
                }
            }
        });
        self.push(
            TAG_SEPARATOR,
            gap,
            0,
            RowKind::Separator(Separator {
                gap,
                hidden,
                range,
                buttons,
            }),
        );
    }

    fn no_newline(&mut self, old: bool, new: bool) {
        let a = old as u32 | (new as u32) << 1;
        self.push(TAG_NO_NEWLINE, a, 0, RowKind::NoNewline { old, new });
    }
}

fn build_file(
    rows: &mut Vec<Row>,
    fi: u32,
    f: &FileDiff,
    st: Option<&FileViewState>,
    opts: &BuildOptions,
) {
    let mut cx = Ctx {
        rows,
        file: f,
        fi,
        style: opts.style,
    };
    if opts.file_headers {
        cx.push(TAG_HEADER, 0, 0, RowKind::FileHeader);
    }
    if st.is_some_and(|s| s.collapsed) {
        return;
    }
    if f.binary {
        cx.push(TAG_BINARY, 0, 0, RowKind::Binary);
        return;
    }
    let changed = f.stats().changed_lines();
    if let Some(limit) = opts.large_diff_changed_lines
        && changed > limit
        && !st.is_some_and(|s| s.render_large)
    {
        cx.push(TAG_LARGE, 0, 0, RowKind::LargeDiff { changed });
        return;
    }
    let all = st.is_some_and(|s| s.expand_all);
    let expanded = st.map(|s| &s.expanded);
    let step = opts.expansion_line_count;
    let threshold = opts.collapsed_context_threshold;
    let n = f.hunks.len() as u32;
    for (hi, h) in f.hunks.iter().enumerate() {
        let hi = hi as u32;
        let range = h.collapsed_before;
        let lead = leading_region(
            f.is_partial,
            range,
            expanded.and_then(|e| e.get(&hi)),
            all,
            threshold,
        );
        // Gap lines sit just above the hunk on both sides.
        if lead.from_start + lead.from_end > 0 {
            let base_old = h.old_index.saturating_sub(range);
            let base_new = h.new_index.saturating_sub(range);
            for k in 0..lead.from_start {
                let (oi, ni) = (base_old + k, base_new + k);
                cx.context(LineKind::ContextExpanded, oi, ni, oi + 1, ni + 1, hi);
            }
            cx.separator(hi, lead.hidden, range, hi == 0, false, step);
            for k in range - lead.from_end..range {
                let (oi, ni) = (base_old + k, base_new + k);
                cx.context(LineKind::ContextExpanded, oi, ni, oi + 1, ni + 1, hi);
            }
        } else {
            cx.separator(hi, lead.hidden, range, hi == 0, false, step);
        }
        hunk_rows(&mut cx, h, hi);
        if hi + 1 == n {
            let trailing = f.trailing_range_size();
            if trailing > 0 {
                let (fs, hidden) = if all || trailing <= threshold {
                    (trailing, 0)
                } else {
                    let fs = expanded
                        .and_then(|e| e.get(&n))
                        .map_or(0, |r| r.from_start)
                        .min(trailing);
                    (fs, trailing - fs)
                };
                let oi0 = h.old_index + h.old_count;
                let ni0 = h.new_index + h.new_count;
                for k in 0..fs {
                    let (oi, ni) = (oi0 + k, ni0 + k);
                    cx.context(LineKind::ContextExpanded, oi, ni, oi + 1, ni + 1, n);
                }
                cx.separator(n, hidden, trailing, false, true, step);
            }
        }
    }
}

fn hunk_rows(cx: &mut Ctx<'_>, h: &Hunk, hi: u32) {
    let mut on = h.old_start.max(1);
    let mut nn = h.new_start.max(1);
    let last_group = h.groups.len().saturating_sub(1);
    for (gi, g) in h.groups.iter().enumerate() {
        let is_last = gi == last_group;
        match *g {
            Group::Context {
                len,
                old_index,
                new_index,
            } => {
                for k in 0..len {
                    cx.context(LineKind::Context, old_index + k, new_index + k, on, nn, hi);
                    on += 1;
                    nn += 1;
                }
                if is_last && (h.no_eof_newline_old || h.no_eof_newline_new) {
                    match cx.style {
                        DiffStyle::Unified => cx.no_newline(true, true),
                        DiffStyle::Split => {
                            cx.no_newline(h.no_eof_newline_old, h.no_eof_newline_new)
                        }
                    }
                }
            }
            Group::Change {
                deletions,
                additions,
                old_index,
                new_index,
            } => {
                let pairs = deletions.min(additions);
                let eof_old = is_last && h.no_eof_newline_old;
                let eof_new = is_last && h.no_eof_newline_new;
                match cx.style {
                    DiffStyle::Unified => {
                        for k in 0..deletions {
                            let mut c =
                                cx.cell(Side::Old, LineKind::Deletion, old_index + k, on + k, hi);
                            c.pair = (k < pairs).then_some(new_index + k);
                            cx.push(
                                TAG_DELETION,
                                old_index + k,
                                0,
                                RowKind::Unified(UnifiedLine {
                                    cell: c,
                                    other_number: None,
                                }),
                            );
                        }
                        if eof_old && deletions > 0 {
                            cx.no_newline(true, false);
                        }
                        for k in 0..additions {
                            let mut c =
                                cx.cell(Side::New, LineKind::Addition, new_index + k, nn + k, hi);
                            c.pair = (k < pairs).then_some(old_index + k);
                            cx.push(
                                TAG_ADDITION,
                                new_index + k,
                                0,
                                RowKind::Unified(UnifiedLine {
                                    cell: c,
                                    other_number: None,
                                }),
                            );
                        }
                        if eof_new && additions > 0 {
                            cx.no_newline(false, true);
                        }
                    }
                    DiffStyle::Split => {
                        for k in 0..deletions.max(additions) {
                            let old = (k < deletions).then(|| {
                                let mut c = cx.cell(
                                    Side::Old,
                                    LineKind::Deletion,
                                    old_index + k,
                                    on + k,
                                    hi,
                                );
                                c.pair = (k < additions).then_some(new_index + k);
                                c
                            });
                            let new = (k < additions).then(|| {
                                let mut c = cx.cell(
                                    Side::New,
                                    LineKind::Addition,
                                    new_index + k,
                                    nn + k,
                                    hi,
                                );
                                c.pair = (k < deletions).then_some(old_index + k);
                                c
                            });
                            let a = old.as_ref().map_or(0, |c| c.index + 1);
                            let b = new.as_ref().map_or(0, |c| c.index + 1);
                            cx.push(TAG_SPLIT, a, b, RowKind::Split(SplitLine { old, new }));
                        }
                        if eof_old || eof_new {
                            cx.no_newline(eof_old, eof_new);
                        }
                    }
                }
                on += deletions;
                nn += additions;
            }
        }
    }
}
