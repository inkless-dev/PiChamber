//! Patch-text helpers ported from the web UI (`lib/diff/patchFileDiff.ts`,
//! `views/diff/diffFormatters.tsx`) and Pierre's `trimPatchContext`.

use crate::model::FileDiff;
use crate::parse::{parse_hunk_header, parse_patch};

/// Context lines the web UI asks the server for (`DEFAULT_CONTEXT_DIFF_LINES`).
pub const DEFAULT_CONTEXT_LINES: u32 = 3;
/// "Load full files" context (`FULL_CONTEXT_DIFF_LINES`).
pub const FULL_CONTEXT_LINES: u32 = 1_000_000;

/// `isBinaryPatch`: a `Binary files … differ` line or a `GIT binary patch` block.
pub fn is_binary_patch(patch: &str) -> bool {
    patch.lines().any(|l| {
        let l = l.strip_suffix('\r').unwrap_or(l);
        (l.starts_with("Binary files ") && l.ends_with(" differ")) || l == "GIT binary patch"
    })
}

/// The web UI's `fileDiffFromPatch`: one file's patch from `/api/git/diff`.
///
/// When the patch is a single hunk starting at line 1 (the server was asked for full context),
/// both file versions are rebuilt from it, the context is trimmed to `context_lines`, and the
/// result carries full contents so hidden lines can be expanded. Otherwise the patch is parsed
/// as is (partial, not expandable). Patches without a file header get a synthetic one.
pub fn file_diff_from_patch(file: &str, patch: &str, context_lines: u32) -> FileDiff {
    if let Some((before, after)) = complete_patch_contents(patch) {
        let trimmed = trim_patch_context(patch, context_lines);
        let parsed = parse_patch(&trimmed).into_iter().next();
        let mut diff = parsed.unwrap_or_else(|| FileDiff::empty(file));
        if diff.name.is_empty() {
            diff.name = file.into();
        }
        return diff.with_contents(&before, &after);
    }
    parse_patch(&with_patch_header(file, patch))
        .into_iter()
        .next()
        .unwrap_or_else(|| FileDiff::empty(file))
}

fn has_unified_header(patch: &str) -> bool {
    let mut prev_minus = false;
    for l in patch.split('\n') {
        if prev_minus && l.starts_with("+++ ") {
            return true;
        }
        prev_minus = l.starts_with("--- ");
    }
    false
}

/// A unified patch of `original` to `modified` with `context` lines around each change, as
/// git would print it (for diffs the server sends as two file versions, such as a commit's).
pub fn patch_from_texts(path: &str, original: &str, modified: &str, context: usize) -> String {
    let diff = similar::TextDiff::from_lines(original, modified);
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    for hunk in diff.unified_diff().context_radius(context).iter_hunks() {
        let text = hunk.to_string();
        out.push_str(&text);
        if !text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// `withPatchHeader`.
pub fn with_patch_header(file: &str, patch: &str) -> String {
    if patch.trim().is_empty() || patch.starts_with("diff --git ") || has_unified_header(patch) {
        return patch.to_string();
    }
    format!(
        "Index: {file}\n===================================================================\n--- {file}\t\n+++ {file}\t\n{patch}"
    )
}

/// `completePatchContents`: rebuild both versions from a single full-context hunk.
pub fn complete_patch_contents(patch: &str) -> Option<(String, String)> {
    if !patch.starts_with("diff --git ") && !has_unified_header(patch) {
        return None;
    }
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut hunk_at = None;
    for (i, l) in lines.iter().enumerate() {
        if is_loose_hunk_header(l) {
            if hunk_at.is_some() {
                return None;
            }
            hunk_at = Some(i);
        }
    }
    let at = hunk_at?;
    let h = parse_hunk_header(lines[at].trim_end_matches('\r'))?;
    if h.old_start > 1 || h.new_start > 1 {
        return None;
    }
    struct L<'a> {
        text: &'a str,
        newline: bool,
    }
    let (mut before, mut after): (Vec<L>, Vec<L>) = (Vec::new(), Vec::new());
    #[derive(Clone, Copy)]
    enum Prev {
        None,
        Del,
        Add,
        Ctx,
    }
    let mut prev = Prev::None;
    for raw in &lines[at + 1..] {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if raw.starts_with("diff --git ") || raw.starts_with("@@ ") {
            break;
        }
        if raw.starts_with('\\') {
            if matches!(prev, Prev::Del | Prev::Ctx)
                && let Some(l) = before.last_mut()
            {
                l.newline = false;
            }
            if matches!(prev, Prev::Add | Prev::Ctx)
                && let Some(l) = after.last_mut()
            {
                l.newline = false;
            }
            continue;
        }
        if let Some(t) = raw.strip_prefix('-') {
            before.push(L {
                text: t,
                newline: true,
            });
            prev = Prev::Del;
        } else if let Some(t) = raw.strip_prefix('+') {
            after.push(L {
                text: t,
                newline: true,
            });
            prev = Prev::Add;
        } else if let Some(t) = raw.strip_prefix(' ') {
            before.push(L {
                text: t,
                newline: true,
            });
            after.push(L {
                text: t,
                newline: true,
            });
            prev = Prev::Ctx;
        }
    }
    let join = |v: &[L]| {
        let mut s = String::new();
        for l in v {
            s.push_str(l.text);
            if l.newline {
                s.push('\n');
            }
        }
        s
    };
    Some((join(&before), join(&after)))
}

/// The web UI's hunk-count regex: `^@@\s+-\d+(,\d+)?\s+\+\d+(,\d+)?\s+@@`.
fn is_loose_hunk_header(l: &str) -> bool {
    let Some(rest) = l.strip_prefix("@@") else {
        return false;
    };
    let ws = |s: &str| -> Option<usize> {
        let n = s.len() - s.trim_start().len();
        (n > 0).then_some(n)
    };
    let range = |s: &str, sign: char| -> Option<usize> {
        let s2 = s.strip_prefix(sign)?;
        let d = s2.bytes().take_while(u8::is_ascii_digit).count();
        if d == 0 {
            return None;
        }
        let mut used = 1 + d;
        if let Some(r) = s2[d..].strip_prefix(',') {
            let d2 = r.bytes().take_while(u8::is_ascii_digit).count();
            if d2 == 0 {
                return None;
            }
            used += 1 + d2;
        }
        Some(used)
    };
    let mut s = rest;
    let Some(n) = ws(s) else { return false };
    s = &s[n..];
    let Some(n) = range(s, '-') else { return false };
    s = &s[n..];
    let Some(n) = ws(s) else { return false };
    s = &s[n..];
    let Some(n) = range(s, '+') else { return false };
    s = &s[n..];
    let Some(n) = ws(s) else { return false };
    s[n..].starts_with("@@")
}

/// Pierre's `trimPatchContext`: keep at most `context` unchanged lines around changes, splitting
/// hunks where more than `2 * context` unchanged lines separate changes. Line numbers are kept;
/// rewritten headers drop the function-context text.
pub fn trim_patch_context(patch: &str, context: u32) -> String {
    let context = context as usize;
    struct H<'a> {
        add_start: i64,
        del_start: i64,
        add_count: i64,
        del_count: i64,
        hunk_lines: Vec<&'a str>,
        context_lines: Vec<&'a str>,
    }
    #[derive(PartialEq)]
    enum Mode {
        Leading,
        Trailing,
        BeforeChange,
    }
    fn flush_context(h: &mut H<'_>, size: usize, mode: Mode) {
        if mode == Mode::Leading && h.context_lines.len() > size {
            let diff = h.context_lines.len() - size;
            h.context_lines.drain(..diff);
            h.add_start += diff as i64;
            h.del_start += diff as i64;
        }
        if mode == Mode::Trailing && h.context_lines.len() > size {
            h.context_lines.truncate(size);
        }
        let n = h.context_lines.len() as i64;
        h.hunk_lines.append(&mut h.context_lines);
        h.add_count += n;
        h.del_count += n;
    }
    fn range(start: i64, count: i64) -> String {
        if count == 1 {
            format!("{start}")
        } else {
            format!("{start},{count}")
        }
    }
    fn flush_hunk(h: &H<'_>, out: &mut Vec<String>) {
        out.push(format!(
            "@@ -{} +{} @@",
            range(h.del_start, h.del_count),
            range(h.add_start, h.add_count)
        ));
        out.extend(h.hunk_lines.iter().map(|s| s.to_string()));
    }

    let mut out: Vec<String> = Vec::new();
    let mut cur: Option<H> = None;
    for line in patch.split('\n') {
        if let Some(hh) = parse_hunk_header(line) {
            if let Some(mut h) = cur.take()
                && !h.hunk_lines.is_empty()
            {
                flush_context(&mut h, context, Mode::Trailing);
                flush_hunk(&h, &mut out);
            }
            cur = Some(H {
                add_start: hh.new_start as i64,
                del_start: hh.old_start as i64,
                add_count: 0,
                del_count: 0,
                hunk_lines: Vec::new(),
                context_lines: Vec::new(),
            });
            continue;
        }
        let Some(h) = cur.as_mut() else {
            out.push(line.to_string());
            continue;
        };
        if line.starts_with(' ') {
            h.context_lines.push(line);
        } else if !line.is_empty() {
            if !h.hunk_lines.is_empty() && h.context_lines.len() > context * 2 {
                let omitted = (h.context_lines.len() - context * 2) as i64;
                let next: Vec<&str> = h.context_lines[h.context_lines.len() - context..].to_vec();
                flush_context(h, context, Mode::Trailing);
                flush_hunk(h, &mut out);
                *h = H {
                    add_start: h.add_start + h.add_count + omitted,
                    del_start: h.del_start + h.del_count + omitted,
                    add_count: 0,
                    del_count: 0,
                    hunk_lines: Vec::new(),
                    context_lines: next,
                };
            }
            let mode = if h.hunk_lines.is_empty() {
                Mode::Leading
            } else {
                Mode::BeforeChange
            };
            flush_context(h, context, mode);
            h.hunk_lines.push(line);
            if line.starts_with('+') {
                h.add_count += 1;
            } else if line.starts_with('-') {
                h.del_count += 1;
            }
        }
    }
    if let Some(mut h) = cur
        && !h.hunk_lines.is_empty()
    {
        flush_context(&mut h, context, Mode::Trailing);
        flush_hunk(&h, &mut out);
    }
    let mut result = out.join("\n");
    if patch.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// `splitPatchIntoHunks`: one standalone patch per hunk, each with the file header, so each can
/// be fed to `git apply`. Empty when there are no hunks.
pub fn split_patch_into_hunks(patch: &str) -> Vec<String> {
    if patch.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = patch
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let is_header = |l: &str| l.starts_with("@@") && l[2..].starts_with(char::is_whitespace);
    let Some(first) = lines.iter().position(|l| is_header(l)) else {
        return Vec::new();
    };
    let header = &lines[..first];
    let mut hunks: Vec<Vec<&str>> = Vec::new();
    for l in &lines[first..] {
        if is_header(l) {
            let mut v = header.to_vec();
            v.push(l);
            hunks.push(v);
        } else if let Some(last) = hunks.last_mut() {
            last.push(l);
        }
    }
    hunks
        .into_iter()
        .map(|h| h.join("\n"))
        .filter(|h| !h.trim().is_empty())
        .map(|h| if h.ends_with('\n') { h } else { h + "\n" })
        .collect()
}

/// `extractHunkPatch`: the standalone patch for hunk `index`.
pub fn extract_hunk_patch(patch: &str, index: usize) -> Option<String> {
    split_patch_into_hunks(patch).into_iter().nth(index)
}

#[cfg(test)]
mod from_texts_tests {
    use super::*;

    #[test]
    fn a_patch_from_two_texts_parses_back() {
        let patch = patch_from_texts("a.txt", "one\ntwo\nthree\n", "one\n2\nthree\nfour\n", 3);
        assert!(patch.starts_with("--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@"));
        let file = crate::parse_patch(&patch).into_iter().next().unwrap();
        assert_eq!(file.stats().additions, 2);
        assert_eq!(file.stats().deletions, 1);
    }
}
