//! Markdown-safe word-boundary snapping and next-reveal lookahead for the reveal pacer.
//!
//! Ported from OpenCode (Rune) `crates/session-view/src/line_reveal/snap.rs` (MIT, Copyright (c)
//! 2026 Anomaly). Inline delimiter closing (`**`, `` ` ``, `[label](url`) is `pc-markdown`'s job.

/// Byte length above which an unfinished Markdown table row releases instead of waiting for `\n`.
pub const TABLE_LONG_ROW_BYTES: usize = 280;

/// First displayable word of a freshly mounted live stream, so a row never opens empty.
pub fn initial_stream_seed(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len()
        && matches!(
            bytes[i],
            b'#' | b'-' | b'*' | b'+' | b'>' | b'0'..=b'9' | b'.' | b')'
        )
    {
        i += 1;
    }
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let cap = (i + 18).min(bytes.len());
    while i < cap && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    snap_stream_slice_with(text, i, false)
}

#[inline]
fn is_word_sep(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\n' | b'\t' | b'.' | b',' | b'!' | b'?' | b';' | b':' | b')' | b']'
    )
}

/// Smallest offset in `(target + 1)..=len` where [`snap_stream_slice_with`] advances past `shown`,
/// so sub-word frames can sleep straight to the next revealable boundary.
pub fn next_reveal_offset(
    text: &str,
    target: usize,
    shown: usize,
    allow_partial_table: bool,
) -> usize {
    let len = text.len();
    if target >= len {
        return len;
    }
    let bytes = text.as_bytes();
    let mut k = target + 1;
    for _ in 0..4 {
        while k < len && !text.is_char_boundary(k) {
            k += 1;
        }
        if k >= len {
            return len;
        }
        let mut sep = None;
        let mut w = k;
        for _ in 0..16 {
            if w == 0 {
                break;
            }
            if is_word_sep(bytes[w - 1]) {
                sep = Some(w);
                break;
            }
            w -= 1;
        }
        let mut m = if let Some(j) = sep.filter(|&j| j < k) {
            let cap = (j + 16).min(len);
            let mut pos = k;
            while pos < cap && !bytes[pos].is_ascii_whitespace() && !is_word_sep(bytes[pos - 1]) {
                pos += 1;
            }
            while pos < len && !text.is_char_boundary(pos) {
                pos += 1;
            }
            pos
        } else {
            k
        };
        if m >= len || snap_stream_slice_with(text, m, allow_partial_table) > shown {
            return m.min(len);
        }
        let ls = text[..m].rfind('\n').map_or(0, |i| i + 1);
        let line_rest = text[ls..m].trim_start();
        if line_rest.is_empty() {
            let nl = text[m..].find('\n').map_or(len, |off| m + off);
            m = text[m..nl]
                .char_indices()
                .find(|&(_, c)| !c.is_whitespace())
                .map_or(nl, |(i, _)| m + i);
        } else if !allow_partial_table && line_rest.starts_with('|') {
            let nl = text[m..].find('\n').map_or(len, |off| m + off);
            let lead_ws = (m - ls) - line_rest.len();
            let first_row = ls == 0 || {
                let before = text[..ls - 1].trim_end_matches([' ', '\t']);
                let prev_ls = before.rfind('\n').map_or(0, |i| i + 1);
                !before[prev_ls..].trim().starts_with('|')
            };
            let mut probe = m.max(
                ls.saturating_add(TABLE_LONG_ROW_BYTES)
                    .saturating_add(if first_row { lead_ws } else { 0 }),
            );
            while probe < nl && !text.is_char_boundary(probe) {
                probe += 1;
            }
            if probe < nl
                && first_row
                && text[ls + lead_ws..probe].trim_end().len() < TABLE_LONG_ROW_BYTES
            {
                probe = text[probe..nl]
                    .char_indices()
                    .find(|&(_, c)| !c.is_whitespace())
                    .map_or(nl, |(i, c)| probe + i + c.len_utf8());
            }
            if probe > m && probe < nl {
                k = probe;
                continue;
            }
            m = nl;
        }
        k = m.saturating_add(1);
    }
    let mut end = k.min(len);
    while end < len && !text.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// Whether a fence info string or prefix may contain a Mermaid diagram.
fn may_have_mermaid(s: &str) -> bool {
    s.contains("mermaid")
}

/// Latest complete Mermaid diagram line or closing fence offset in `text[..limit]`, so diagram
/// lines commit as the cursor crosses them.
fn diagram_commit_floor(text: &str, limit: usize) -> usize {
    let prefix = &text[..limit];
    if (!prefix.contains("```") && !prefix.contains("~~~")) || !may_have_mermaid(prefix) {
        return 0;
    }
    let mut open: Option<(u8, usize, bool)> = None;
    let mut floor = 0usize;
    let mut start = 0usize;
    for (off, _) in prefix.match_indices('\n') {
        let end = off + 1;
        let line = prefix[start..off]
            .trim_end()
            .trim_start_matches([' ', '\t', '>']);
        let bytes = line.as_bytes();
        let mark = bytes.first().copied().unwrap_or(0);
        if line.starts_with("```") || line.starts_with("~~~") {
            let run = bytes.iter().take_while(|&&b| b == mark).count();
            match open {
                Some((om, olen, diagram))
                    if mark == om && run >= olen && bytes[run..].is_empty() =>
                {
                    if diagram {
                        floor = end;
                    }
                    open = None;
                }
                Some((_, _, diagram)) => {
                    if diagram {
                        floor = end;
                    }
                }
                None if mark == b'~' || !bytes[run..].contains(&b'`') => {
                    open = Some((mark, run, may_have_mermaid(line)));
                }
                None => {}
            }
        } else if let Some((_, _, true)) = open {
            floor = end;
        }
        start = end;
    }
    if let Some((om, olen, true)) = open {
        let tail = prefix[start..]
            .trim_start_matches([' ', '\t', '>'])
            .trim_end();
        let bytes = tail.as_bytes();
        if bytes.first() == Some(&om) {
            let run = bytes.iter().take_while(|&&b| b == om).count();
            if run >= olen
                && bytes[run..].is_empty()
                && !text[limit..].contains('\n')
                && text[limit..]
                    .bytes()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
            {
                floor = start + prefix[start..].trim_end().len();
            }
        }
    }
    floor
}

/// Snap `n` back to a clean word boundary and strip any dangling bare block marker (`1. `, `- `,
/// `### `, an opening fence, `| ---`) or incomplete table row, so a new block never mounts
/// half-empty.
pub fn snap_stream_slice_with(text: &str, n: usize, allow_partial_table: bool) -> usize {
    let mut n = n.min(text.len());
    while n > 0 && !text.is_char_boundary(n) {
        n -= 1;
    }
    let diagram_floor = diagram_commit_floor(text, n);
    let bytes = text.as_bytes();
    if n < text.len() && !bytes.get(n).is_some_and(u8::is_ascii_whitespace) {
        let mut w = n;
        for _ in 0..16 {
            if w == 0 || is_word_sep(bytes[w - 1]) {
                break;
            }
            w -= 1;
        }
        if w > 0 && text.is_char_boundary(w) && (n - w) < 16 {
            n = w;
        }
    }
    if !allow_partial_table {
        let cur_ls = text[..n].rfind('\n').map_or(0, |i| i + 1);
        if text[cur_ls..n].trim_start().starts_with('|') && (n - cur_ls) < TABLE_LONG_ROW_BYTES {
            n = cur_ls.saturating_sub(1);
        }
    }
    loop {
        let trimmed = text[..n].trim_end_matches([' ', '\t']);
        if trimmed.is_empty() {
            return diagram_floor;
        }
        let ls = trimmed.rfind('\n').map_or(0, |i| i + 1);
        let last = trimmed[ls..].trim();
        let drop_line = is_bare_block_prefix(last)
            || (!allow_partial_table
                && last.starts_with('|')
                && last.len() < TABLE_LONG_ROW_BYTES
                && (ls == 0 || {
                    let before = trimmed[..ls - 1].trim_end_matches([' ', '\t']);
                    let prev_ls = before.rfind('\n').map_or(0, |i| i + 1);
                    !before[prev_ls..].trim().starts_with('|')
                }));
        if drop_line {
            if ls == 0 {
                return diagram_floor;
            }
            n = ls.saturating_sub(1);
            continue;
        }
        break;
    }
    n.max(diagram_floor)
}

fn is_bare_block_prefix(line: &str) -> bool {
    let stem = line.strip_suffix(['.', ')']).unwrap_or(line);
    line.is_empty()
        || line.bytes().all(|b| b == b'#')
        || line.bytes().all(|b| b == b'`')
        || line.bytes().all(|b| b == b'~')
        || matches!(line, "-" | "*" | "+" | ">" | "|" | "---" | "***" | "___")
        || (!stem.is_empty() && stem.len() <= 4 && stem.bytes().all(|b| b.is_ascii_digit()))
        || (line.starts_with('|') && line.bytes().all(|b| matches!(b, b'|' | b'-' | b':' | b' ')))
        || ((line.starts_with("```") || line.starts_with("~~~")) && !line.contains(' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_back_to_word_boundary() {
        let t = "Hello wonderful world";
        assert_eq!(snap_stream_slice_with(t, 9, false), 6); // mid "wonderful" -> after "Hello "
        assert_eq!(snap_stream_slice_with(t, t.len(), false), t.len());
    }

    #[test]
    fn hides_bare_block_markers() {
        assert_eq!(snap_stream_slice_with("Intro\n\n- ", 9, false), 5);
        assert_eq!(snap_stream_slice_with("Intro\n\n## ", 10, false), 5);
        assert_eq!(snap_stream_slice_with("Intro\n\n12. ", 11, false), 5);
        assert_eq!(snap_stream_slice_with("Intro\n\n```", 10, false), 5);
    }

    #[test]
    fn holds_partial_table_row() {
        let t = "| a | b |\n| --- | --- |\n| 1 | 2";
        let full_rows = "| a | b |\n| --- | --- |".len();
        assert!(snap_stream_slice_with(t, t.len(), false) <= full_rows);
        assert_eq!(snap_stream_slice_with(t, t.len(), true), t.len());
    }

    #[test]
    fn never_splits_utf8() {
        let t = "naïve café über";
        for n in 0..=t.len() {
            let s = snap_stream_slice_with(t, n, false);
            assert!(t.is_char_boundary(s));
            let k = next_reveal_offset(t, n.min(t.len()), s, false);
            assert!(t.is_char_boundary(k));
        }
    }

    #[test]
    fn seed_skips_markers() {
        assert_eq!(initial_stream_seed("## Heading here"), "## Heading".len());
        assert_eq!(initial_stream_seed(""), 0);
    }
}
