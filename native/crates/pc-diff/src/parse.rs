//! Unified-diff parser for `git diff` output and plain `diff -u` patches. Follows
//! `@pierre/diffs`' `parsePatchFiles` / `processFile` semantics (see README for the deliberate
//! differences).

use std::collections::HashMap;
use std::sync::Arc;

use crate::model::{ChangeKind, FileDiff, Group, Hunk, first_index, path_id};
use crate::text::{Text, memchr};

/// Parse a patch with any number of files. Never fails: malformed lines are skipped the way
/// Pierre skips them.
pub fn parse_patch(input: &str) -> Vec<FileDiff> {
    parse_patch_arc(Arc::from(input))
}

/// [`parse_patch`] over an already shared buffer; line text borrows from it.
pub fn parse_patch_arc(src: Arc<str>) -> Vec<FileDiff> {
    Parser::new(src).run()
}

/// `@@ -a,b +c,d @@ context` (Pierre's `parseHunkHeader`). Missing counts default to 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HunkHeader {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// Byte offset of the context text within the line, if any.
    pub context_at: Option<usize>,
}

pub(crate) fn parse_hunk_header(line: &str) -> Option<HunkHeader> {
    let b = line.as_bytes();
    if !line.starts_with("@@ -") {
        return None;
    }
    let mut i = 4;
    let (old_start, j) = read_uint(b, i)?;
    i = j;
    let mut old_count = 1;
    if b.get(i) == Some(&b',') {
        let (v, j) = read_uint(b, i + 1)?;
        old_count = v;
        i = j;
    }
    if b.get(i) != Some(&b' ') || b.get(i + 1) != Some(&b'+') {
        return None;
    }
    i += 2;
    let (new_start, j) = read_uint(b, i)?;
    i = j;
    let mut new_count = 1;
    if b.get(i) == Some(&b',') {
        let (v, j) = read_uint(b, i + 1)?;
        new_count = v;
        i = j;
    }
    if b.get(i..i + 3) != Some(b" @@") {
        return None;
    }
    let context_at = (b.get(i + 3) == Some(&b' ')).then_some(i + 4);
    Some(HunkHeader {
        old_start,
        old_count,
        new_start,
        new_count,
        context_at,
    })
}

fn read_uint(b: &[u8], start: usize) -> Option<(u32, usize)> {
    let mut i = start;
    let mut v: u32 = 0;
    while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
        v = v.saturating_mul(10).saturating_add((d - b'0') as u32);
        i += 1;
    }
    (i > start).then_some((v, i))
}

struct Parser {
    src: Arc<str>,
    /// `(start, end)` of each line without `\n` and without a trailing `\r`.
    lines: Vec<(u32, u32)>,
    crlf: Vec<bool>,
    is_git: bool,
    files: Vec<FileDiff>,
    seen: HashMap<Arc<str>, u32>,
}

/// Per-file header facts collected before the first hunk.
#[derive(Default)]
struct Header {
    git_old: Option<String>,
    git_new: Option<String>,
    minus: Option<String>,
    plus: Option<String>,
    minus_dev_null: bool,
    plus_dev_null: bool,
    rename_from: Option<String>,
    rename_to: Option<String>,
    copy_from: Option<String>,
    copy_to: Option<String>,
    similarity: Option<u32>,
    change: Option<ChangeKind>,
}

struct Building {
    file: FileDiff,
    header: Header,
}

impl Parser {
    fn new(src: Arc<str>) -> Self {
        let bytes = src.as_bytes();
        let mut lines = Vec::with_capacity(bytes.len() / 32 + 1);
        let mut crlf = Vec::with_capacity(bytes.len() / 32 + 1);
        let mut start = 0usize;
        while start < bytes.len() {
            let nl = memchr(b'\n', &bytes[start..]).map(|i| start + i);
            let (mut end, next) = match nl {
                Some(i) => (i, i + 1),
                None => (bytes.len(), bytes.len()),
            };
            let cr = end > start && bytes[end - 1] == b'\r';
            if cr {
                end -= 1;
            }
            lines.push((start as u32, end as u32));
            crlf.push(cr);
            start = next;
        }
        let is_git = src.starts_with("diff --git") || src.contains("\ndiff --git");
        Self {
            src,
            lines,
            crlf,
            is_git,
            files: Vec::new(),
            seen: HashMap::new(),
        }
    }

    fn line(&self, i: usize) -> &str {
        let (s, e) = self.lines[i];
        &self.src[s as usize..e as usize]
    }

    fn text(&self, i: usize, skip: usize) -> Text {
        let (s, e) = self.lines[i];
        let s = (s as usize + skip).min(e as usize);
        Text::new(&self.src, s..e as usize)
    }

    fn run(mut self) -> Vec<FileDiff> {
        let n = self.lines.len();
        let mut cur: Option<Building> = None;
        let mut i = 0;
        while i < n {
            let line = self.line(i);
            if self.is_git && line.starts_with("diff --git") {
                let mut b = Building::new();
                parse_diff_git_line(line, &mut b.header);
                self.finish(cur.take());
                cur = Some(b);
                i += 1;
                continue;
            }
            if !self.is_git && self.is_unified_file_header(i) {
                self.finish(cur.take());
                let mut b = Building::new();
                self.header_line(i, &mut b);
                self.header_line(i + 1, &mut b);
                cur = Some(b);
                i += 2;
                continue;
            }
            if let Some(h) = parse_hunk_header(line) {
                // A bare hunk with no file header still renders (tool-output patches).
                let b = cur.get_or_insert_with(Building::new);
                i = self.parse_hunk(b, h, i);
                continue;
            }
            if let Some(b) = cur.as_mut()
                && b.file.hunks.is_empty()
            {
                self.header_line(i, b);
            }
            i += 1;
        }
        self.finish(cur.take());
        self.files
    }

    /// `--- x` followed by `+++ y`, both with a non-blank path (Pierre's
    /// `isUnifiedDiffFileHeaderAt`).
    fn is_unified_file_header(&self, i: usize) -> bool {
        let header_line = |l: &str, p: &str| {
            l.strip_prefix(p).is_some_and(|rest| {
                rest.starts_with([' ', '\t']) && !rest.trim_start_matches([' ', '\t']).is_empty()
            })
        };
        i + 1 < self.lines.len()
            && header_line(self.line(i), "---")
            && header_line(self.line(i + 1), "+++")
    }

    fn header_line(&self, i: usize, b: &mut Building) {
        let line = self.line(i);
        let h = &mut b.header;
        if let Some(rest) = line
            .strip_prefix("--- ")
            .or_else(|| line.strip_prefix("---\t"))
        {
            match header_path(rest, self.is_git) {
                HeaderPath::DevNull => h.minus_dev_null = true,
                HeaderPath::Path(p) => h.minus = Some(p),
                HeaderPath::None => {}
            }
            return;
        }
        if let Some(rest) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("+++\t"))
        {
            match header_path(rest, self.is_git) {
                HeaderPath::DevNull => h.plus_dev_null = true,
                HeaderPath::Path(p) => h.plus = Some(p),
                HeaderPath::None => {}
            }
            return;
        }
        if line.starts_with("Binary files ") && line.ends_with(" differ")
            || line == "GIT binary patch"
        {
            b.file.binary = true;
            return;
        }
        if !self.is_git {
            return;
        }
        let f = &mut b.file;
        if let Some(v) = line.strip_prefix("new mode ") {
            f.mode = Some(Arc::from(v.trim()));
        } else if let Some(v) = line.strip_prefix("old mode ") {
            f.prev_mode = Some(Arc::from(v.trim()));
        } else if let Some(v) = line.strip_prefix("new file mode") {
            h.change = Some(ChangeKind::Added);
            f.mode = Some(Arc::from(v.trim()));
        } else if let Some(v) = line.strip_prefix("deleted file mode") {
            h.change = Some(ChangeKind::Deleted);
            f.mode = Some(Arc::from(v.trim()));
        } else if let Some(v) = line.strip_prefix("similarity index ") {
            h.similarity = v.trim().trim_end_matches('%').parse().ok();
        } else if let Some(v) = line.strip_prefix("index ") {
            // `index abc..def 100644`
            let mut parts = v.split_whitespace();
            if let Some((a, z)) = parts.next().and_then(|r| r.split_once("..")) {
                f.old_oid = Some(Arc::from(a));
                f.new_oid = Some(Arc::from(z));
            }
            if let Some(m) = parts.next() {
                f.mode = Some(Arc::from(m));
            }
        } else if let Some(v) = line.strip_prefix("rename from ") {
            h.rename_from = Some(unquote_path(v.trim()));
        } else if let Some(v) = line.strip_prefix("rename to ") {
            h.rename_to = Some(unquote_path(v.trim()));
        } else if let Some(v) = line.strip_prefix("copy from ") {
            h.copy_from = Some(unquote_path(v.trim()));
        } else if let Some(v) = line.strip_prefix("copy to ") {
            h.copy_to = Some(unquote_path(v.trim()));
        }
    }

    /// Parse the hunk whose header is line `at`; returns the index of the first line after it.
    fn parse_hunk(&self, b: &mut Building, h: HunkHeader, at: usize) -> usize {
        let f = &mut b.file;
        let context = h.context_at.map(|c| {
            let (s, e) = self.lines[at];
            Text::new(&self.src, (s as usize + c).min(e as usize)..e as usize)
        });
        let mut hunk = Hunk {
            old_start: h.old_start,
            old_count: h.old_count,
            new_start: h.new_start,
            new_count: h.new_count,
            old_index: f.old_lines.len() as u32,
            new_index: f.new_lines.len() as u32,
            additions: 0,
            deletions: 0,
            context,
            header: self.text(at, 0),
            groups: Vec::new(),
            collapsed_before: 0,
            no_eof_newline_old: false,
            no_eof_newline_new: false,
        };
        let (mut parsed_old, mut parsed_new) = (0u32, 0u32);
        enum Last {
            None,
            Add,
            Del,
            Ctx,
        }
        let mut last = Last::None;
        let mut i = at + 1;
        while i < self.lines.len() {
            let line = self.line(i);
            let first = line.as_bytes().first().copied();
            if first == Some(b'\\') {
                if let Some(g) = hunk.groups.last() {
                    match (g, &last) {
                        (Group::Context { .. }, _) => {
                            hunk.no_eof_newline_old = true;
                            hunk.no_eof_newline_new = true;
                        }
                        (_, Last::Del) => hunk.no_eof_newline_old = true,
                        (_, Last::Add) => hunk.no_eof_newline_new = true,
                        _ => {}
                    }
                }
                i += 1;
                continue;
            }
            if parsed_old >= h.old_count && parsed_new >= h.new_count {
                break;
            }
            // A truncated hunk ends at the next hunk or file.
            if line.starts_with("@@ -") && parse_hunk_header(line).is_some()
                || self.is_git && line.starts_with("diff --git")
            {
                break;
            }
            if self.crlf[i] {
                f.crlf = true;
            }
            match first {
                Some(b'+') => {
                    let idx = f.new_lines.len() as u32;
                    push_change(&mut hunk.groups, f.old_lines.len() as u32, idx, false);
                    f.new_lines.push(self.text(i, 1));
                    parsed_new += 1;
                    hunk.additions += 1;
                    last = Last::Add;
                }
                Some(b'-') => {
                    let idx = f.old_lines.len() as u32;
                    push_change(&mut hunk.groups, idx, f.new_lines.len() as u32, true);
                    f.old_lines.push(self.text(i, 1));
                    parsed_old += 1;
                    hunk.deletions += 1;
                    last = Last::Del;
                }
                // An empty line where both sides still expect lines is a context line whose
                // leading space was stripped (editors, some mail clients).
                Some(b' ') | None
                    if first.is_some()
                        || (parsed_old < h.old_count && parsed_new < h.new_count) =>
                {
                    let (oi, ni) = (f.old_lines.len() as u32, f.new_lines.len() as u32);
                    match hunk.groups.last_mut() {
                        Some(Group::Context { len, .. }) => *len += 1,
                        _ => hunk.groups.push(Group::Context {
                            len: 1,
                            old_index: oi,
                            new_index: ni,
                        }),
                    }
                    let t = self.text(i, 1);
                    f.old_lines.push(t.clone());
                    f.new_lines.push(t);
                    parsed_old += 1;
                    parsed_new += 1;
                    last = Last::Ctx;
                }
                _ => {
                    // Pierre logs and skips lines with an unknown first character.
                }
            }
            i += 1;
        }
        let prev_end = f
            .hunks
            .last()
            .map(|p| first_index(p.new_start, p.new_count) + p.new_count)
            .unwrap_or(0);
        hunk.collapsed_before = first_index(h.new_start, h.new_count).saturating_sub(prev_end);
        f.hunks.push(hunk);
        i
    }

    fn finish(&mut self, b: Option<Building>) {
        let Some(Building {
            mut file,
            header: h,
        }) = b
        else {
            return;
        };
        let is_git = self.is_git;
        // Names: `diff --git` first, then `---`/`+++`, then rename/copy lines (Pierre's order).
        let mut name = h.git_new.clone().unwrap_or_default();
        let mut prev = h.git_old.clone();
        let mut h = h;
        // `diff -u a/x b/x` style prefixes outside git: strip them when both sides have them, so
        // the file is not mistaken for a rename (Pierre keeps them).
        if !is_git
            && let (Some(m), Some(p)) = (&h.minus, &h.plus)
            && m.starts_with("a/")
            && p.starts_with("b/")
        {
            h.minus = Some(m[2..].to_string());
            h.plus = Some(p[2..].to_string());
        }
        if let Some(m) = &h.minus {
            prev = Some(m.clone());
            name = m.clone();
        }
        if let Some(p) = &h.plus {
            name = p.clone();
        }
        if let Some(f) = h.rename_from.clone().or_else(|| h.copy_from.clone()) {
            prev = Some(f);
        }
        if let Some(t) = h.rename_to.clone().or_else(|| h.copy_to.clone()) {
            name = t;
        }
        if name.is_empty()
            && let Some(m) = &h.minus
        {
            // `+++ /dev/null`: a deletion keeps the old name.
            name = m.clone();
        }

        let has_hunks = !file.hunks.is_empty();
        let mut change = h.change.unwrap_or_default();
        if is_git {
            if h.copy_from.is_some() || h.copy_to.is_some() {
                change = if h.similarity == Some(100) || !has_hunks {
                    ChangeKind::CopiedPure
                } else {
                    ChangeKind::CopiedChanged
                };
            } else if let Some(sim) = h.similarity {
                change = if sim == 100 {
                    ChangeKind::RenamedPure
                } else {
                    ChangeKind::RenamedChanged
                };
            } else if h.change.is_none() && prev.as_deref().is_some_and(|p| p != name) {
                // `rename from/to` without a similarity line (hand-written patches).
                change = if has_hunks {
                    ChangeKind::RenamedChanged
                } else {
                    ChangeKind::RenamedPure
                };
            }
        } else if prev.as_deref().is_some_and(|p| p != name)
            && !h.minus_dev_null
            && !h.plus_dev_null
        {
            change = if has_hunks {
                ChangeKind::RenamedChanged
            } else {
                ChangeKind::RenamedPure
            };
        } else if h.minus_dev_null && !h.plus_dev_null {
            change = ChangeKind::Added;
        } else if h.plus_dev_null && !h.minus_dev_null {
            change = ChangeKind::Deleted;
        }
        if h.minus_dev_null && change == ChangeKind::Modified {
            change = ChangeKind::Added;
        }
        if h.plus_dev_null && change == ChangeKind::Modified {
            change = ChangeKind::Deleted;
        }
        file.change = change;
        file.prev_name = if change.is_rename() || change.is_copy() {
            prev.map(Arc::from)
        } else {
            None
        };
        // Only report the old mode when it changed.
        if file.prev_mode.is_some() && file.prev_mode == file.mode {
            file.prev_mode = None;
        }
        let name: Arc<str> = Arc::from(name);
        let salt = self.seen.entry(name.clone()).or_insert(0);
        file.id = path_id(&name, *salt);
        *salt += 1;
        file.name = name;
        self.files.push(file);
    }
}

impl Building {
    fn new() -> Self {
        Self {
            file: FileDiff::empty(""),
            header: Header::default(),
        }
    }
}

fn push_change(groups: &mut Vec<Group>, old_index: u32, new_index: u32, deletion: bool) {
    if !matches!(groups.last(), Some(Group::Change { .. })) {
        groups.push(Group::Change {
            deletions: 0,
            additions: 0,
            old_index,
            new_index,
        });
    }
    if let Some(Group::Change {
        deletions,
        additions,
        ..
    }) = groups.last_mut()
    {
        if deletion {
            *deletions += 1;
        } else {
            *additions += 1;
        }
    }
}

enum HeaderPath {
    DevNull,
    Path(String),
    None,
}

/// The path in a `---`/`+++` line: up to a tab, unquoted, `a/`/`b/` stripped for git.
fn header_path(rest: &str, is_git: bool) -> HeaderPath {
    let rest = rest.trim_start_matches([' ', '\t']);
    let raw = if rest.starts_with('"') {
        rest
    } else {
        rest.split('\t').next().unwrap_or("").trim_end()
    };
    if raw.is_empty() {
        return HeaderPath::None;
    }
    let path = unquote_path(raw);
    if path == "/dev/null" {
        return HeaderPath::DevNull;
    }
    if is_git {
        return HeaderPath::Path(strip_prefix(&path).to_string());
    }
    HeaderPath::Path(path)
}

fn strip_prefix(p: &str) -> &str {
    p.strip_prefix("a/")
        .or_else(|| p.strip_prefix("b/"))
        .unwrap_or(p)
}

/// `diff --git a/x b/y`, with git's C-style quoting for unusual paths.
fn parse_diff_git_line(line: &str, h: &mut Header) {
    let rest = line.trim_start_matches("diff --git").trim();
    let (old, new) = if rest.starts_with('"') {
        let (old, after) = take_quoted(rest);
        let after = after.trim_start();
        let new = if after.starts_with('"') {
            take_quoted(after).0
        } else {
            after.to_string()
        };
        (old, new)
    } else if let Some((old, new)) = split_symmetric(rest) {
        (old.to_string(), new.to_string())
    } else if let Some(at) = rest.find(" b/") {
        let new = &rest[at + 1..];
        let new = if new.starts_with('"') {
            take_quoted(new).0
        } else {
            new.to_string()
        };
        (rest[..at].to_string(), new)
    } else {
        return;
    };
    h.git_old = Some(strip_prefix(&old).to_string());
    h.git_new = Some(strip_prefix(&new).to_string());
}

/// `a/<p> b/<p>` with the same path on both sides, so spaces in the path are unambiguous.
fn split_symmetric(rest: &str) -> Option<(&str, &str)> {
    if rest.len() < 5 || rest.len().is_multiple_of(2) {
        return None;
    }
    let mid = rest.len() / 2;
    if !rest.is_char_boundary(mid) || rest.as_bytes()[mid] != b' ' {
        return None;
    }
    let (a, b) = (&rest[..mid], &rest[mid + 1..]);
    (a.len() > 2 && a.get(2..) == b.get(2..)).then_some((a, b))
}

/// Returns the unquoted string and the remainder after the closing quote.
fn take_quoted(s: &str) -> (String, &str) {
    let b = s.as_bytes();
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return (unquote_path(&s[..=i]), &s[i + 1..]),
            _ => i += 1,
        }
    }
    (unquote_path(s), "")
}

/// Undo git's C-style path quoting (`"a/caf\303\251"`). Unquoted input is returned as is.
pub(crate) fn unquote_path(s: &str) -> String {
    let Some(inner) = s
        .strip_prefix('"')
        .map(|r| r.strip_suffix('"').unwrap_or(r))
    else {
        return s.to_string();
    };
    let b = inner.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        i += 2;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut v = (c - b'0') as u32;
                let mut k = 0;
                while k < 2 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + (b[i] - b'0') as u32;
                    i += 1;
                    k += 1;
                }
                out.push(v as u8);
            }
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
