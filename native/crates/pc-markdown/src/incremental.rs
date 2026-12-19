//! Incremental `parse` for streaming text: when the new text extends the old one, only the tail
//! from a safe restart block is parsed again. The result always equals `parse(new_text)`.
//!
//! Restart rule (see README.md): CommonMark block structure is decided line by line. Appended
//! text can only extend the last, unterminated line and add lines after it; every earlier line
//! keeps its content and its line ending. pulldown-cmark looks at most one line ahead (a table
//! header checks the next line for a delimiter row). So a top-level block that starts on a line
//! that is followed by at least one more terminated line was opened, and the block before it
//! closed, by terminated lines alone. Its predecessors are final, and the parser state at its
//! first line is a fresh document. Parsing from that line's start gives the same blocks as the
//! full parse, with source offsets shifted. Link reference definitions are global (a definition
//! anywhere changes links everywhere), so a document that has one is always parsed in full.

use std::ops::Range;
use std::sync::Arc;

use crate::ast::{Block, Inline, parse_tracked};

/// Incremental parser for one growing Markdown source.
///
/// Blocks are shared: a block kept from the previous update, or re-parsed to an equal value, is
/// the same `Arc`, so callers can compare with `Arc::ptr_eq` before falling back to `==`.
#[derive(Clone, Debug, Default)]
pub struct IncrementalParse {
    text: String,
    blocks: Vec<Arc<Block>>,
    /// Start of the line on which each block starts.
    starts: Vec<usize>,
    /// End of each block's source range.
    ends: Vec<usize>,
    /// The text has a link reference definition: always parse in full.
    has_refs: bool,
    /// `starts`/`ends` match `blocks`.
    tracked: bool,
    /// At least one update has run (distinguishes the empty text from "never parsed").
    primed: bool,
    /// Leading blocks reused unparsed by the last update.
    kept: usize,
    /// Source offset the last update parsed from (0 for a full parse).
    parsed_from: usize,
}

impl IncrementalParse {
    pub fn new() -> Self {
        Self::default()
    }

    /// The current text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The current blocks, equal to `parse(self.text())`.
    pub fn blocks(&self) -> &[Arc<Block>] {
        &self.blocks
    }

    /// Leading blocks the last update reused without parsing them again.
    pub fn kept(&self) -> usize {
        self.kept
    }

    /// Byte offset the last update started parsing at (0 means a full parse).
    pub fn parsed_from(&self) -> usize {
        self.parsed_from
    }

    /// Replace the text and return its blocks. Appends re-parse only the tail; any other change
    /// (an edit, a shrink, a reference definition) parses the whole text.
    pub fn update(&mut self, new_text: &str) -> &[Arc<Block>] {
        if self.primed && new_text == self.text {
            self.kept = self.blocks.len();
            self.parsed_from = new_text.len();
            return &self.blocks;
        }
        let append =
            self.primed && self.tracked && !self.has_refs && new_text.starts_with(&self.text);
        let restart = if append { self.restart_index() } else { 0 };
        if restart == 0 || !self.parse_tail(new_text, restart) {
            self.parse_full(new_text);
        }
        self.text.clear();
        self.text.push_str(new_text);
        self.primed = true;
        &self.blocks
    }

    /// Index of the first block to parse again after an append (0: parse everything).
    fn restart_index(&self) -> usize {
        let second_last_line = complete_line_starts(&self.text).1;
        // The last block that starts on a line followed by another terminated line.
        let Some(mut r) = self.starts.iter().rposition(|&s| s < second_last_line) else {
            return 0;
        };
        // Never cut through the previous block (only possible with odd line endings).
        while r > 0 && self.ends[r - 1] > self.starts[r] {
            r -= 1;
        }
        r
    }

    /// Re-parse from block `restart`. Returns false when the tail must be parsed in full.
    fn parse_tail(&mut self, new_text: &str, restart: usize) -> bool {
        let base = self.starts[restart];
        let tail = parse_tracked(&new_text[base..]);
        // A definition in the new text can change links in the kept blocks.
        let Some(ranges) = tail.ranges.filter(|_| !tail.has_refs) else {
            return false;
        };
        let old = std::mem::take(&mut self.blocks);
        let mut blocks = Vec::with_capacity(restart + tail.blocks.len());
        blocks.extend(old[..restart].iter().cloned());
        for (j, mut block) in tail.blocks.into_iter().enumerate() {
            shift_block(&mut block, base);
            let ix = restart + j;
            match old.get(ix) {
                Some(prev) if **prev == block => blocks.push(Arc::clone(prev)),
                _ => blocks.push(Arc::new(block)),
            }
        }
        self.blocks = blocks;
        self.starts.truncate(restart);
        self.ends.truncate(restart);
        for r in ranges {
            self.starts
                .push(line_start(new_text, r.start + base).max(base));
            self.ends.push(r.end + base);
        }
        self.kept = restart;
        self.parsed_from = base;
        true
    }

    fn parse_full(&mut self, new_text: &str) {
        let parsed = parse_tracked(new_text);
        let old = std::mem::take(&mut self.blocks);
        self.blocks = parsed
            .blocks
            .into_iter()
            .enumerate()
            .map(|(i, b)| match old.get(i) {
                Some(prev) if **prev == b => Arc::clone(prev),
                _ => Arc::new(b),
            })
            .collect();
        self.has_refs = parsed.has_refs;
        self.tracked = parsed.ranges.is_some();
        self.starts.clear();
        self.ends.clear();
        if let Some(ranges) = parsed.ranges {
            for r in ranges {
                self.starts.push(line_start(new_text, r.start));
                self.ends.push(r.end);
            }
        }
        self.kept = 0;
        self.parsed_from = 0;
    }
}

/// Start of the line containing byte `at` (after the previous `\n` or `\r`).
fn line_start(text: &str, at: usize) -> usize {
    text.as_bytes()[..at]
        .iter()
        .rposition(|&b| b == b'\n' || b == b'\r')
        .map_or(0, |i| i + 1)
}

/// `(start of the last line, start of the second-to-last line)`, where a line ends at `\n`, or at
/// `\r` unless that `\r` is the last byte (an appended `\n` would make it part of `\r\n`).
fn complete_line_starts(text: &str) -> (usize, usize) {
    let bytes = text.as_bytes();
    let mut found = [0usize; 2];
    let mut n = 0;
    let mut i = bytes.len();
    while i > 0 && n < 2 {
        i -= 1;
        let ends_line = match bytes[i] {
            b'\n' => true,
            b'\r' => i + 1 < bytes.len() && bytes[i + 1] != b'\n',
            _ => false,
        };
        if ends_line {
            found[n] = i + 1;
            n += 1;
        }
    }
    match n {
        2 => (found[0], found[1]),
        1 => (found[0], 0),
        _ => (0, 0),
    }
}

fn shift_inlines(inl: &mut [Inline], by: usize) {
    for i in inl {
        i.src = shift_range(&i.src, by);
    }
}

fn shift_range(r: &Range<usize>, by: usize) -> Range<usize> {
    r.start + by..r.end + by
}

fn shift_block(block: &mut Block, by: usize) {
    if by == 0 {
        return;
    }
    match block {
        Block::Paragraph(inl) | Block::Heading { content: inl, .. } => shift_inlines(inl, by),
        Block::List { items, .. } => {
            for item in items {
                for b in &mut item.blocks {
                    shift_block(b, by);
                }
            }
        }
        Block::BlockQuote(blocks) => {
            for b in blocks {
                shift_block(b, by);
            }
        }
        Block::Table { head, rows, .. } => {
            for cell in head.iter_mut().chain(rows.iter_mut().flatten()) {
                shift_inlines(cell, by);
            }
        }
        Block::Code { .. } | Block::Rule | Block::Html(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::parse;

    fn plain(blocks: &[Arc<Block>]) -> Vec<Block> {
        blocks.iter().map(|b| (**b).clone()).collect()
    }

    #[test]
    fn line_starts() {
        assert_eq!(complete_line_starts(""), (0, 0));
        assert_eq!(complete_line_starts("a"), (0, 0));
        assert_eq!(complete_line_starts("a\n"), (2, 0));
        assert_eq!(complete_line_starts("a\nb\nc"), (4, 2));
        assert_eq!(complete_line_starts("a\r\nb\r"), (3, 0));
        assert_eq!(complete_line_starts("a\rb\rc"), (4, 2));
        assert_eq!(line_start("ab\ncd", 4), 3);
        assert_eq!(line_start("ab\r\ncd", 5), 4);
    }

    #[test]
    fn appends_reuse_the_head() {
        let mut p = IncrementalParse::new();
        let a = "# Title\n\nOne para.\n\nTwo para.\n\n- a\n- b\n";
        p.update(a);
        let first: Vec<_> = p.blocks().to_vec();
        let b = format!("{a}\nmore text here\n\n");
        p.update(&b);
        assert_eq!(plain(p.blocks()), parse(&b));
        assert!(p.kept() >= 2, "kept {}", p.kept());
        assert!(Arc::ptr_eq(&first[0], &p.blocks()[0]));
        assert!(Arc::ptr_eq(&first[1], &p.blocks()[1]));
    }

    #[test]
    fn refs_and_edits_parse_in_full() {
        let mut p = IncrementalParse::new();
        p.update("see [x]\n\npara\n\nmore\n\n");
        let t = "see [x]\n\npara\n\nmore\n\n[x]: https://a.b\n";
        assert_eq!(plain(p.update(t)), parse(t));
        assert_eq!(p.parsed_from(), 0);
        let t2 = "see [y]\n\npara\n";
        assert_eq!(plain(p.update(t2)), parse(t2));
        assert_eq!(p.parsed_from(), 0);
        assert_eq!(plain(p.update("")), parse(""));
        assert_eq!(plain(p.update("x")), parse("x"));
    }
}
