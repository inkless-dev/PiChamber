//! Lazy syntax highlighting for diff rows through pc-markdown's syntect highlighter.
//!
//! The highlighter is whole-snippet and stateful, so the unit of work is a *side*: the whole old
//! or new file when contents are attached (Pierre highlights both full files), or one hunk's
//! lines on one side for patch-only diffs (Pierre's per-hunk buckets). syntect's pure-Rust regex
//! backend costs roughly 0.3 ms (Rust) to 0.9 ms (TypeScript) per line, so sides longer than
//! [`HighlightCache::max_unit_lines`] are cut into chunks of that many lines, each tokenized
//! from a fresh state (a construct spanning a chunk boundary, such as a long block comment, can
//! be misread there, as with Pierre's per-hunk buckets). Only units touched by the
//! requested row range are produced, as [`HighlightJob`]s that are `Send` and can run on a
//! background thread; results go back in with [`HighlightCache::insert`]. Rows paint plain until
//! their unit lands.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

pub use pc_markdown::highlight::{FontStyle, Span, Token};

use crate::model::{FileDiff, Side};
use crate::rows::{DiffRows, LineCell, RowKind};

/// The web UI's `LARGE_CONTENT_BYTES`: above this (either side), no highlighting.
pub const LARGE_CONTENT_BYTES: usize = 500_000;
/// The web UI's `tokenizeMaxLineLength`: longer lines render plain.
pub const TOKENIZE_MAX_LINE_LENGTH: usize = 1000;

/// One highlight unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HighlightKey {
    pub file: u64,
    /// [`FileDiff::fingerprint`], so refreshed content never reuses old spans.
    pub fingerprint: u64,
    pub side: Side,
    pub bucket: Bucket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bucket {
    /// The whole side (full contents attached).
    File,
    /// One hunk's lines on that side (patch only).
    Hunk(u32),
    /// Lines `[n * max_unit_lines, (n + 1) * max_unit_lines)` of a long side.
    Chunk(u32),
}

/// Work for one unit. Owns its text, so it can move to another thread.
#[derive(Clone, Debug)]
pub struct HighlightJob {
    pub key: HighlightKey,
    pub lang: String,
    /// Index of the first line of `text` in [`FileDiff::lines`].
    pub first_index: u32,
    text: String,
    /// `(relative line, byte length)` of lines blanked out for being too long.
    long_lines: Vec<(u32, u32)>,
}

impl HighlightJob {
    /// Tokenize. Pure; call off the UI thread.
    pub fn run(self) -> HighlightResult {
        let lines = pc_markdown::highlight::highlight(&self.text, Some(&self.lang)).map(|mut v| {
            for (i, len) in &self.long_lines {
                if let Some(slot) = v.get_mut(*i as usize) {
                    *slot = plain(*len as usize);
                }
            }
            v
        });
        HighlightResult {
            key: self.key,
            first_index: self.first_index,
            lines,
        }
    }
}

fn plain(len: usize) -> Vec<Span> {
    if len == 0 {
        return Vec::new();
    }
    vec![Span {
        range: 0..len,
        token: Token::Foreground,
        style: FontStyle::default(),
    }]
}

#[derive(Clone, Debug)]
pub struct HighlightResult {
    pub key: HighlightKey,
    pub first_index: u32,
    /// `None`: unknown language, paint plain.
    pub lines: Option<Vec<Vec<Span>>>,
}

#[derive(Debug)]
enum Entry {
    Plain,
    Lines {
        first_index: u32,
        lines: Vec<Vec<Span>>,
    },
}

/// Default [`HighlightCache::max_unit_lines`].
pub const DEFAULT_MAX_UNIT_LINES: u32 = 200;

/// Highlight results per unit plus in-flight bookkeeping (one job per unit, rule 7).
#[derive(Debug)]
pub struct HighlightCache {
    entries: HashMap<HighlightKey, Entry>,
    pending: HashSet<HighlightKey>,
    /// Full-content sides longer than this are highlighted in chunks of this many lines.
    pub max_unit_lines: u32,
}

impl Default for HighlightCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            pending: HashSet::new(),
            max_unit_lines: DEFAULT_MAX_UNIT_LINES,
        }
    }
}

impl HighlightCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Jobs for units touched by `rows[range]` that are neither cached nor in flight; they are
    /// marked in flight. `lang` maps a file and side to a language id (see
    /// [`language_for_path`]); `None` paints that side plain.
    pub fn jobs_for(
        &mut self,
        files: &[FileDiff],
        rows: &DiffRows,
        range: Range<usize>,
        lang: impl Fn(&FileDiff, Side) -> Option<String>,
    ) -> Vec<HighlightJob> {
        let mut jobs = Vec::new();
        let end = range.end.min(rows.len());
        let mut fingerprints: HashMap<u32, u64> = HashMap::new();
        for row in &rows.rows[range.start.min(end)..end] {
            let Some(file) = files.get(row.file as usize) else {
                continue;
            };
            let mut visit = |cell: &LineCell| {
                let fp = *fingerprints
                    .entry(row.file)
                    .or_insert_with(|| file.fingerprint());
                let key = unit_key(file, fp, cell, self.max_unit_lines);
                if self.entries.contains_key(&key) || self.pending.contains(&key) {
                    return;
                }
                let (o, n) = file.side_bytes();
                let Some(lang) = lang(file, cell.side).filter(|_| o.max(n) <= LARGE_CONTENT_BYTES)
                else {
                    self.entries.insert(key, Entry::Plain);
                    return;
                };
                self.pending.insert(key);
                jobs.push(make_job(file, key, lang, self.max_unit_lines));
            };
            match &row.kind {
                RowKind::Unified(u) => visit(&u.cell),
                RowKind::Split(s) => {
                    if let Some(c) = &s.old {
                        visit(c);
                    }
                    if let Some(c) = &s.new {
                        visit(c);
                    }
                }
                _ => {}
            }
        }
        jobs
    }

    pub fn insert(&mut self, r: HighlightResult) {
        self.pending.remove(&r.key);
        let entry = match r.lines {
            Some(lines) => Entry::Lines {
                first_index: r.first_index,
                lines,
            },
            None => Entry::Plain,
        };
        self.entries.insert(r.key, entry);
    }

    /// Run the jobs for `range` on this thread (tests, small diffs).
    pub fn highlight_blocking(
        &mut self,
        files: &[FileDiff],
        rows: &DiffRows,
        range: Range<usize>,
        lang: impl Fn(&FileDiff, Side) -> Option<String>,
    ) {
        for job in self.jobs_for(files, rows, range, lang) {
            let r = job.run();
            self.insert(r);
        }
    }

    /// Spans for a cell: `Some(&[])` for an empty line, `None` while pending or when plain.
    pub fn spans(&self, file: &FileDiff, cell: &LineCell) -> Option<&[Span]> {
        self.spans_with_fingerprint(file, file.fingerprint(), cell)
    }

    /// [`Self::spans`] with a precomputed [`FileDiff::fingerprint`] (per-frame callers).
    pub fn spans_with_fingerprint(
        &self,
        file: &FileDiff,
        fingerprint: u64,
        cell: &LineCell,
    ) -> Option<&[Span]> {
        match self
            .entries
            .get(&unit_key(file, fingerprint, cell, self.max_unit_lines))?
        {
            Entry::Plain => None,
            Entry::Lines { first_index, lines } => lines
                .get(cell.index.checked_sub(*first_index)? as usize)
                .map(Vec::as_slice),
        }
    }

    pub fn is_pending(&self, key: &HighlightKey) -> bool {
        self.pending.contains(key)
    }

    /// Forget a file's units (e.g. its job was cancelled).
    pub fn invalidate_file(&mut self, file: u64) {
        self.entries.retain(|k, _| k.file != file);
        self.pending.retain(|k| k.file != file);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
    }
}

fn unit_key(file: &FileDiff, fingerprint: u64, cell: &LineCell, max_unit: u32) -> HighlightKey {
    let max_unit = max_unit.max(1);
    let bucket = if file.is_partial {
        Bucket::Hunk(cell.hunk)
    } else if file.lines(cell.side).len() > max_unit as usize {
        Bucket::Chunk(cell.index / max_unit)
    } else {
        Bucket::File
    };
    HighlightKey {
        file: file.id,
        fingerprint,
        side: cell.side,
        bucket,
    }
}

fn make_job(file: &FileDiff, key: HighlightKey, lang: String, max_unit: u32) -> HighlightJob {
    let len = file.lines(key.side).len();
    let range = match key.bucket {
        Bucket::File => 0..len,
        Bucket::Hunk(h) => file.hunk_side_range(h as usize, key.side),
        Bucket::Chunk(c) => {
            let m = max_unit.max(1) as usize;
            let s = (c as usize * m).min(len);
            s..(s + m).min(len)
        }
    };
    let lines = &file.lines(key.side)[range.clone()];
    let mut text = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    let mut long_lines = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.len() > TOKENIZE_MAX_LINE_LENGTH && l.chars().count() > TOKENIZE_MAX_LINE_LENGTH {
            long_lines.push((i as u32, l.len() as u32));
        } else {
            text.push_str(l);
        }
        text.push('\n');
    }
    HighlightJob {
        key,
        lang,
        first_index: range.start as u32,
        text,
        long_lines,
    }
}

/// Language id for a path, for pc-markdown's highlighter (which maps extensions and Shiki ids).
/// The old side should use [`FileDiff::old_name`] (Pierre uses `prevName ?? name`).
pub fn language_for_path(path: &str) -> Option<String> {
    let base = path.rsplit('/').next().unwrap_or(path);
    let lower = base.to_ascii_lowercase();
    match lower.as_str() {
        "dockerfile" | "containerfile" => return Some("Dockerfile".into()),
        "makefile" | "gnumakefile" => return Some("make".into()),
        _ => {}
    }
    if lower.starts_with("dockerfile.") {
        return Some("Dockerfile".into());
    }
    let (stem, ext) = lower.rsplit_once('.')?;
    if stem.is_empty() && ext.is_empty() {
        return None;
    }
    Some(ext.to_string())
}

/// Default `lang` callback: by path, old side by its previous name.
pub fn language_by_name(file: &FileDiff, side: Side) -> Option<String> {
    match side {
        Side::Old => language_for_path(file.old_name()),
        Side::New => language_for_path(&file.name),
    }
}
