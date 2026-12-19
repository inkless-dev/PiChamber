//! Intra-line change ranges for a paired removed/added line (Pierre's
//! `computeLineDiffDecorations`, which runs jsdiff's `diffWordsWithSpace` or `diffChars`).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::highlight::LARGE_CONTENT_BYTES;
use crate::model::{FileDiff, Side};
use crate::rows::LineCell;

/// Pierre's `lineDiffType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineDiffType {
    /// No intra-line ranges. The web UI's setting (`lineDiffType: 'none'`).
    #[default]
    None,
    /// Word tokens; each changed run is its own range.
    Word,
    /// Word tokens; a one-character unchanged gap between changes joins them (Pierre's default).
    WordAlt,
    /// Character diff.
    Char,
}

/// Pierre's default `maxLineDiffLength`: longer lines get no intra-line ranges.
pub const MAX_LINE_DIFF_LENGTH: usize = 1000;

/// Changed byte ranges on each side, sorted and non-overlapping.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineRanges {
    pub old: Vec<Range<usize>>,
    pub new: Vec<Range<usize>>,
}

/// Ranges for one pair, or `None` when disabled or a line is longer than `max_len` (counted in
/// chars; Pierre counts UTF-16 units).
pub fn line_ranges(old: &str, new: &str, ty: LineDiffType, max_len: usize) -> Option<LineRanges> {
    if ty == LineDiffType::None {
        return None;
    }
    if too_long(old, max_len) || too_long(new, max_len) {
        return None;
    }
    let (a, b) = if ty == LineDiffType::Char {
        (char_tokens(old), char_tokens(new))
    } else {
        (word_tokens(old), word_tokens(new))
    };
    let at = |toks: &[&str], base: &str, i: usize| -> usize {
        toks.get(i)
            .map(|t| t.as_ptr() as usize - base.as_ptr() as usize)
            .unwrap_or(base.len())
    };
    // jsdiff-style items: (kind, side text range). Consecutive same-kind runs are merged.
    #[derive(Clone, Copy, PartialEq)]
    enum K {
        Same,
        Del,
        Add,
    }
    let mut items: Vec<(K, Range<usize>, Range<usize>)> = Vec::new();
    let mut push = |k: K, o: Range<usize>, n: Range<usize>| {
        if let Some(last) = items.last_mut()
            && last.0 == k
        {
            last.1.end = o.end.max(last.1.end);
            last.2.end = n.end.max(last.2.end);
            return;
        }
        items.push((k, o, n));
    };
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => push(
                K::Same,
                at(&a, old, old_index)..at(&a, old, old_index + len),
                at(&b, new, new_index)..at(&b, new, new_index + len),
            ),
            DiffOp::Delete {
                old_index, old_len, ..
            } => push(
                K::Del,
                at(&a, old, old_index)..at(&a, old, old_index + old_len),
                0..0,
            ),
            DiffOp::Insert {
                new_index, new_len, ..
            } => push(
                K::Add,
                0..0,
                at(&b, new, new_index)..at(&b, new, new_index + new_len),
            ),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                push(
                    K::Del,
                    at(&a, old, old_index)..at(&a, old, old_index + old_len),
                    0..0,
                );
                push(
                    K::Add,
                    0..0,
                    at(&b, new, new_index)..at(&b, new, new_index + new_len),
                );
            }
        }
    }

    // `pushOrJoinSpan` per side: (changed, range).
    let join = ty == LineDiffType::WordAlt;
    let mut old_spans: Vec<(bool, Range<usize>)> = Vec::new();
    let mut new_spans: Vec<(bool, Range<usize>)> = Vec::new();
    let last_item = items.len().saturating_sub(1);
    for (i, (k, o, n)) in items.iter().enumerate() {
        let is_last = i == last_item;
        match k {
            K::Same => {
                push_or_join(&mut old_spans, o.clone(), false, join, is_last, old);
                push_or_join(&mut new_spans, n.clone(), false, join, is_last, new);
            }
            K::Del => push_or_join(&mut old_spans, o.clone(), true, join, is_last, old),
            K::Add => push_or_join(&mut new_spans, n.clone(), true, join, is_last, new),
        }
    }
    Some(LineRanges {
        old: changed(old_spans),
        new: changed(new_spans),
    })
}

/// Intra-line ranges per paired line, computed on demand for visible rows and kept.
#[derive(Debug, Default)]
pub struct IntralineCache {
    map: HashMap<(u64, u32, u32), Option<Arc<LineRanges>>>,
}

impl IntralineCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ranges for a changed cell with a partner, or `None` (unpaired, disabled, too long, or the
    /// file is over the web UI's large-content limit). Pick the side with `cell.side`.
    pub fn get(
        &mut self,
        file: &FileDiff,
        cell: &LineCell,
        ty: LineDiffType,
    ) -> Option<Arc<LineRanges>> {
        let partner = cell.pair?;
        let (old_i, new_i) = match cell.side {
            Side::Old => (cell.index, partner),
            Side::New => (partner, cell.index),
        };
        let key = (file.fingerprint() ^ ty as u64, old_i, new_i);
        if let Some(v) = self.map.get(&key) {
            return v.clone();
        }
        let (ob, nb) = file.side_bytes();
        let max = if ob.max(nb) > LARGE_CONTENT_BYTES {
            0
        } else {
            MAX_LINE_DIFF_LENGTH
        };
        let old = file.old_lines.get(old_i as usize)?;
        let new = file.new_lines.get(new_i as usize)?;
        let v = line_ranges(old, new, ty, max).map(Arc::new);
        self.map.insert(key, v.clone());
        v
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }
}

fn too_long(s: &str, max: usize) -> bool {
    s.len() > max && s.chars().count() > max
}

fn push_or_join(
    arr: &mut Vec<(bool, Range<usize>)>,
    r: Range<usize>,
    is_change: bool,
    join: bool,
    is_last: bool,
    text: &str,
) {
    let neutral = !is_change;
    if let Some(last) = arr.last_mut()
        && join
        && !is_last
    {
        let last_neutral = !last.0;
        let one_char = text[r.clone()].chars().nth(1).is_none() && !r.is_empty();
        if neutral == last_neutral || (neutral && one_char && !last_neutral) {
            last.1.end = r.end;
            return;
        }
    }
    arr.push((is_change, r));
}

/// Changed spans, adjacent ones merged.
fn changed(spans: Vec<(bool, Range<usize>)>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (c, r) in spans {
        if !c || r.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.end == r.start
        {
            last.end = r.end;
            continue;
        }
        out.push(r);
    }
    out
}

/// jsdiff's extended word characters (`extendedWordChars`).
fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '_'
        || matches!(c as u32,
            0xAD | 0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0x2C6 | 0x2C8..=0x2D7 | 0x2DE..=0x2FF
            | 0x1E00..=0x1EFF)
}

/// `diffWordsWithSpace` tokens: `\r?\n`, word runs, horizontal-whitespace runs, or any other
/// single character.
pub(crate) fn word_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let mut end = i + c.len_utf8();
        if c == '\r' && matches!(it.peek(), Some((_, '\n'))) {
            let (j, n) = it.next().unwrap_or((end, '\n'));
            end = j + n.len_utf8();
        } else if c == '\n' {
        } else if is_word_char(c) {
            while let Some(&(j, d)) = it.peek() {
                if !is_word_char(d) {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
        } else if c.is_whitespace() && c != '\r' {
            while let Some(&(j, d)) = it.peek() {
                if !d.is_whitespace() || d == '\n' || d == '\r' {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
        }
        out.push(&s[i..end]);
    }
    out
}

fn char_tokens(s: &str) -> Vec<&str> {
    s.char_indices()
        .map(|(i, c)| &s[i..i + c.len_utf8()])
        .collect()
}
