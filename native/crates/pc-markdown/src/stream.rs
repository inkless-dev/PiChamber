//! Streaming block split, ported from `components/chat/markdown/markdownStreamBlocks.ts`.
//!
//! While a message streams, every top-level block except the last two is frozen: CommonMark block
//! parsing is line-based, so appended text can only reshape the last couple of blocks. Later
//! updates parse only the unfrozen tail. The last block is "live": the web UI shows it as raw text
//! (a paragraph, or pre-wrap for fences, lists and quotes) until more blocks follow or the
//! message settles, and nothing is highlighted until it settles.

use std::ops::Range;

use pulldown_cmark::{Event, Parser};

use crate::ast::options;

/// Blocks kept re-parsable at the tail (`UNSTABLE_TAIL_BLOCKS`).
const UNSTABLE_TAIL_BLOCKS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Rendered as Markdown.
    Full,
    /// The growing tail, rendered as raw text.
    Live,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamBlock {
    /// Byte range in the message text. `start` is stable for frozen blocks, so it keys caches.
    pub range: Range<usize>,
    pub mode: Mode,
    /// Syntax-highlight code in this block (only after the message settles).
    pub highlight: bool,
}

/// Top-level block ranges of `text`, offsets relative to `text`.
pub fn top_level_blocks(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for (ev, range) in Parser::new_ext(text, options()).into_offset_iter() {
        match ev {
            Event::Start(_) => {
                if depth == 0 {
                    out.push(range);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(range),
            _ => {}
        }
    }
    out
}

/// `hasReferenceDefinitions`: reference links and footnotes span blocks, so the whole message
/// stays one block.
pub fn has_reference_definitions(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(rest) = line.strip_prefix('[') else {
            return false;
        };
        let Some(close) = rest.find("]:") else {
            return false;
        };
        if close == 0 {
            return false;
        }
        let after = &rest[close + 2..];
        if rest.starts_with('^') {
            after.starts_with(|c: char| c.is_whitespace())
        } else {
            after.starts_with(|c: char| c.is_whitespace()) && !after.trim().is_empty()
        }
    })
}

/// `hasOpenFence`: the block starts a code fence that has not closed yet.
pub fn has_open_fence(raw: &str) -> bool {
    let Some((ch, size)) = fence_open(raw) else {
        return false;
    };
    let last = raw.trim_end().lines().last().unwrap_or("").trim();
    let closed =
        last.len() >= size && last.chars().all(|c| c == ch) && raw.trim_end().lines().count() > 1;
    !closed
}

fn fence_open(raw: &str) -> Option<(char, usize)> {
    let first = raw.lines().next()?;
    let indent = first.len() - first.trim_start_matches([' ', '\t']).len();
    if indent > 3 {
        return None;
    }
    let rest = &first[indent..];
    let ch = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let size = rest.chars().take_while(|c| *c == ch).count();
    (size >= 3).then_some((ch, size))
}

/// `isPreformattedLiveMarkdown`: live tails that keep their newlines (fences, lists, quotes).
pub fn is_preformatted_live(raw: &str) -> bool {
    let start = raw.trim_start_matches('\n');
    if fence_open(start).is_some() {
        return true;
    }
    let indent = start.len() - start.trim_start_matches([' ', '\t']).len();
    if indent > 3 {
        return false;
    }
    let s = &start[indent..];
    if s.starts_with("> ") || s.starts_with("- ") || s.starts_with("* ") || s.starts_with("+ ") {
        return true;
    }
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") "))
}

/// `streamMarkdownBlocks` for a settled message: the whole text as one full block.
pub fn settled(text: &str) -> Vec<StreamBlock> {
    vec![StreamBlock {
        range: 0..text.len(),
        mode: Mode::Full,
        highlight: true,
    }]
}

/// `IncrementalMarkdownStream`.
#[derive(Debug, Default)]
pub struct IncrementalStream {
    prev: String,
    frozen_end: usize,
    frozen: Vec<StreamBlock>,
    cached: Vec<StreamBlock>,
}

impl IncrementalStream {
    pub fn new() -> Self {
        Self::default()
    }

    /// Blocks for the current text of a streaming message.
    pub fn update(&mut self, text: &str) -> &[StreamBlock] {
        if !self.cached.is_empty() && text == self.prev {
            return &self.cached;
        }
        if !text.starts_with(self.prev.as_str()) || self.frozen_end > text.len() {
            self.frozen_end = 0;
            self.frozen.clear();
        }
        self.prev.clear();
        self.prev.push_str(text);
        if has_reference_definitions(text) {
            self.frozen_end = 0;
            self.frozen.clear();
            self.cached = vec![live(0..text.len())];
            return &self.cached;
        }

        let base = self.frozen_end;
        let tail = &text[base..];
        let ranges: Vec<Range<usize>> = top_level_blocks(tail)
            .into_iter()
            .map(|r| r.start + base..r.end + base)
            .collect();
        let freeze = ranges.len().saturating_sub(UNSTABLE_TAIL_BLOCKS);
        for r in &ranges[..freeze] {
            self.frozen.push(StreamBlock {
                range: r.clone(),
                mode: Mode::Full,
                highlight: false,
            });
        }
        let unfrozen = &ranges[freeze..];
        if let Some(first) = unfrozen.first() {
            self.frozen_end = first.start;
        }
        let mut next = self.frozen.clone();
        for (i, r) in unfrozen.iter().enumerate() {
            let is_last = i + 1 == unfrozen.len();
            next.push(if is_last {
                live(r.start..text.len())
            } else {
                StreamBlock {
                    range: r.clone(),
                    mode: Mode::Full,
                    highlight: false,
                }
            });
        }
        if next.is_empty() {
            next.push(live(0..text.len()));
        }
        self.cached = next;
        &self.cached
    }
}

fn live(range: Range<usize>) -> StreamBlock {
    StreamBlock {
        range,
        mode: Mode::Live,
        highlight: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_and_preformatted_tails() {
        assert!(has_open_fence("```ts\nlet a"));
        assert!(!has_open_fence("```ts\nlet a\n```"));
        assert!(has_open_fence("````\nx\n```"));
        assert!(is_preformatted_live("- item"));
        assert!(is_preformatted_live("12) item"));
        assert!(is_preformatted_live("> quote"));
        assert!(!is_preformatted_live("plain words"));
        assert!(has_reference_definitions("see [x]\n\n[x]: https://a.b"));
        assert!(has_reference_definitions("note[^1]\n\n[^1]: text"));
        assert!(!has_reference_definitions("[x] is not a def"));
    }

    #[test]
    fn last_block_is_live_and_earlier_blocks_freeze() {
        let mut s = IncrementalStream::new();
        let text = "# A\n\npara one\n\n- x\n- y\n\ntail words";
        let blocks = s.update(text).to_vec();
        assert_eq!(blocks.len(), 4);
        assert!(blocks[..3].iter().all(|b| b.mode == Mode::Full));
        assert_eq!(blocks[3].mode, Mode::Live);
        assert_eq!(&text[blocks[3].range.clone()], "tail words");
        assert_eq!(&text[blocks[0].range.clone()].trim_end(), &"# A");
    }

    /// Streaming character by character must end with the same block boundaries as one parse of
    /// the full text (frozen blocks never move, the tail re-parses correctly).
    #[test]
    fn incremental_matches_full_parse_on_every_prefix() {
        let text = "# Release checklist\n\nHere's **what** I found.\n\n## Summary\n\n- one `a`\n- two\n\n> quote line\n\n```ts\nconst x = 1;\n\nconst y = 2;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nDone.\n";
        let mut s = IncrementalStream::new();
        for end in (1..=text.len()).filter(|i| text.is_char_boundary(*i)) {
            let prefix = &text[..end];
            let got: Vec<Range<usize>> = s
                .update(prefix)
                .iter()
                .map(|b| b.range.start..b.range.end)
                .collect();
            let full = top_level_blocks(prefix);
            assert_eq!(
                got.len(),
                full.len().max(1),
                "prefix {end}: {got:?} vs {full:?}"
            );
            for (g, f) in got.iter().zip(&full) {
                assert_eq!(g.start, f.start, "prefix {end}: block starts differ");
            }
        }
    }

    #[test]
    fn non_append_change_resets() {
        let mut s = IncrementalStream::new();
        s.update("a\n\nb\n\nc\n\nd");
        let blocks = s.update("x\n\ny").to_vec();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].range.start, 0);
    }
}
