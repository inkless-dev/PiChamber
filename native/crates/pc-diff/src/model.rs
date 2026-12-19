//! The parsed diff: files, hunks and content groups. Mirrors `@pierre/diffs`' `FileDiffMetadata`
//! (see README) with Rust names.

use std::sync::Arc;

use crate::text::{Text, split_contents};

/// What happened to the file (Pierre's `ChangeTypes`, plus copies, which Pierre folds into
/// renames).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ChangeKind {
    #[default]
    Modified,
    Added,
    Deleted,
    /// `similarity index 100%`: path changed, content did not.
    RenamedPure,
    RenamedChanged,
    CopiedPure,
    CopiedChanged,
}

impl ChangeKind {
    pub fn is_rename(self) -> bool {
        matches!(self, Self::RenamedPure | Self::RenamedChanged)
    }
    pub fn is_copy(self) -> bool {
        matches!(self, Self::CopiedPure | Self::CopiedChanged)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The previous version (`-` lines, Pierre's "deletions").
    Old,
    /// The new version (`+` lines, Pierre's "additions").
    New,
}

/// A run of same-type lines inside a hunk (Pierre's `ContextContent` / `ChangeContent`). Indices
/// point into [`FileDiff::old_lines`] / [`FileDiff::new_lines`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Context {
        len: u32,
        old_index: u32,
        new_index: u32,
    },
    Change {
        deletions: u32,
        additions: u32,
        old_index: u32,
        new_index: u32,
    },
}

impl Group {
    pub fn unified_len(&self) -> u32 {
        match *self {
            Group::Context { len, .. } => len,
            Group::Change {
                deletions,
                additions,
                ..
            } => deletions + additions,
        }
    }
    pub fn split_len(&self) -> u32 {
        match *self {
            Group::Context { len, .. } => len,
            Group::Change {
                deletions,
                additions,
                ..
            } => deletions.max(additions),
        }
    }
}

/// One `@@ -a,b +c,d @@` block.
#[derive(Clone, Debug)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// First index of this hunk's old-side lines in [`FileDiff::old_lines`].
    pub old_index: u32,
    pub new_index: u32,
    /// `+` lines.
    pub additions: u32,
    /// `-` lines.
    pub deletions: u32,
    /// Text after the second `@@` (function context), if any.
    pub context: Option<Text>,
    /// The raw header line.
    pub header: Text,
    pub groups: Vec<Group>,
    /// Unchanged lines between the previous hunk (or file start) and this one, from the header
    /// line numbers.
    pub collapsed_before: u32,
    /// `\ No newline at end of file` applies to the old side's last line in this hunk.
    pub no_eof_newline_old: bool,
    pub no_eof_newline_new: bool,
}

impl Hunk {
    pub fn unified_line_count(&self) -> u32 {
        self.groups.iter().map(Group::unified_len).sum()
    }
    pub fn split_line_count(&self) -> u32 {
        self.groups.iter().map(Group::split_len).sum()
    }
}

/// Insertions and deletions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
}

impl DiffStats {
    pub fn changed_lines(&self) -> u32 {
        self.additions + self.deletions
    }
    pub fn total<'a>(files: impl IntoIterator<Item = &'a FileDiff>) -> Self {
        files.into_iter().fold(Self::default(), |acc, f| {
            let s = f.stats();
            Self {
                files: acc.files + 1,
                additions: acc.additions + s.additions,
                deletions: acc.deletions + s.deletions,
            }
        })
    }
}

/// One file's diff.
#[derive(Clone, Debug)]
pub struct FileDiff {
    /// Stable identity for view state (FNV-1a of the path, disambiguated if a patch names the
    /// same path twice). Survives re-parsing the same file.
    pub id: u64,
    pub name: Arc<str>,
    /// Previous path, only for renames and copies.
    pub prev_name: Option<Arc<str>>,
    pub change: ChangeKind,
    /// New (or only) git file mode, e.g. `100644`.
    pub mode: Option<Arc<str>>,
    /// Previous mode, only when the mode changed.
    pub prev_mode: Option<Arc<str>>,
    pub old_oid: Option<Arc<str>>,
    pub new_oid: Option<Arc<str>>,
    /// `Binary files … differ` / `GIT binary patch`.
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    /// Partial: context and `-` lines from the patch, in order. Full: the whole old file.
    pub old_lines: Vec<Text>,
    /// Partial: context and `+` lines from the patch, in order. Full: the whole new file.
    pub new_lines: Vec<Text>,
    /// True when built from a patch alone (no hidden context can be expanded).
    pub is_partial: bool,
    /// Some line ended in `\r\n`.
    pub crlf: bool,
}

impl FileDiff {
    pub fn empty(name: &str) -> Self {
        Self {
            id: path_id(name, 0),
            name: Arc::from(name),
            prev_name: None,
            change: ChangeKind::Modified,
            mode: None,
            prev_mode: None,
            old_oid: None,
            new_oid: None,
            binary: false,
            hunks: Vec::new(),
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            is_partial: true,
            crlf: false,
        }
    }

    pub fn stats(&self) -> DiffStats {
        let (mut additions, mut deletions) = (0, 0);
        for h in &self.hunks {
            additions += h.additions;
            deletions += h.deletions;
        }
        DiffStats {
            files: 1,
            additions,
            deletions,
        }
    }

    /// The name the old side had (`prev_name` for renames, else `name`).
    pub fn old_name(&self) -> &str {
        self.prev_name.as_deref().unwrap_or(&self.name)
    }

    /// Mode changed without (or alongside) content changes.
    pub fn mode_changed(&self) -> bool {
        self.prev_mode.is_some() && self.mode.is_some() && self.prev_mode != self.mode
    }

    /// Unchanged lines after the last hunk that can be revealed (full contents only). Pierre's
    /// `getTrailingContextRangeSize`; a side mismatch (stale contents) is clamped instead of
    /// throwing.
    pub fn trailing_range_size(&self) -> u32 {
        let Some(last) = self.hunks.last() else {
            return 0;
        };
        if self.is_partial || self.old_lines.is_empty() || self.new_lines.is_empty() {
            return 0;
        }
        let new_rem = self.new_lines.len() as i64 - (last.new_index + last.new_count) as i64;
        let old_rem = self.old_lines.len() as i64 - (last.old_index + last.old_count) as i64;
        if new_rem <= 0 && old_rem <= 0 {
            return 0;
        }
        new_rem.min(old_rem).max(0) as u32
    }

    /// Rows this file takes in split style with every gap collapsed to nothing (Pierre's
    /// `splitLineCount`, which counts collapsed lines too: see [`Self::split_line_count_expanded`]).
    pub fn split_line_count(&self) -> u32 {
        self.hunks.iter().map(Hunk::split_line_count).sum()
    }
    pub fn unified_line_count(&self) -> u32 {
        self.hunks.iter().map(Hunk::unified_line_count).sum()
    }
    /// Pierre's `splitLineCount`: hunk rows plus every collapsed line (as if fully expanded).
    pub fn split_line_count_expanded(&self) -> u32 {
        self.split_line_count() + self.collapsed_total()
    }
    pub fn unified_line_count_expanded(&self) -> u32 {
        self.unified_line_count() + self.collapsed_total()
    }
    fn collapsed_total(&self) -> u32 {
        let before: u32 = self.hunks.iter().map(|h| h.collapsed_before).sum();
        before + self.trailing_range_size()
    }

    /// Approximate byte size of each side (sum of line lengths plus newlines), for the
    /// large-content cut-offs.
    pub fn side_bytes(&self) -> (usize, usize) {
        let sum = |lines: &[Text]| lines.iter().map(|l| l.len() + 1).sum::<usize>();
        (sum(&self.old_lines), sum(&self.new_lines))
    }

    /// Cheap content fingerprint (hunk headers, line counts, object ids) for cache keys, so a
    /// refreshed diff of the same path never reuses stale highlights.
    pub fn fingerprint(&self) -> u64 {
        let mut h: u64 = self.id ^ 0x9e37_79b9_7f4a_7c15;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(17);
        };
        mix(self.old_lines.len() as u64);
        mix(self.new_lines.len() as u64);
        mix(self.is_partial as u64);
        for hk in &self.hunks {
            mix((hk.old_start as u64) << 32 | hk.old_count as u64);
            mix((hk.new_start as u64) << 32 | hk.new_count as u64);
        }
        for s in [&self.old_oid, &self.new_oid].into_iter().flatten() {
            mix(path_id(s, 0));
        }
        let sample = |lines: &[Text]| {
            lines.first().map_or(0, |l| path_id(l, 0)) ^ lines.last().map_or(0, |l| path_id(l, 1))
        };
        mix(sample(&self.old_lines));
        mix(sample(&self.new_lines));
        h
    }

    /// Lines of `side` that belong to hunk `hunk` (context plus that side's changes), as a range
    /// of indices into [`Self::lines`].
    pub fn hunk_side_range(&self, hunk: usize, side: Side) -> std::ops::Range<usize> {
        let Some(h) = self.hunks.get(hunk) else {
            return 0..0;
        };
        let (start, count) = match side {
            Side::Old => (h.old_index, h.deletions),
            Side::New => (h.new_index, h.additions),
        };
        let ctx: u32 = h
            .groups
            .iter()
            .map(|g| match g {
                Group::Context { len, .. } => *len,
                Group::Change { .. } => 0,
            })
            .sum();
        let len = self.lines(side).len();
        let s = (start as usize).min(len);
        s..(s + (count + ctx) as usize).min(len)
    }

    pub fn lines(&self, side: Side) -> &[Text] {
        match side {
            Side::Old => &self.old_lines,
            Side::New => &self.new_lines,
        }
    }

    /// Attach the complete old and new contents, making hidden context expandable (Pierre's
    /// `processFile(patch, { oldFile, newFile })`). Hunk indices become `line number - 1`.
    pub fn with_contents(mut self, old: &str, new: &str) -> Self {
        let old_src: Arc<str> = Arc::from(old);
        let new_src: Arc<str> = Arc::from(new);
        let (old_lines, c1) = split_contents(&old_src);
        let (new_lines, c2) = split_contents(&new_src);
        self.old_lines = old_lines;
        self.new_lines = new_lines;
        self.crlf |= c1 || c2;
        self.is_partial = false;
        for h in &mut self.hunks {
            let old_index = first_index(h.old_start, h.old_count);
            let new_index = first_index(h.new_start, h.new_count);
            let (d_old, d_new) = (
                old_index as i64 - h.old_index as i64,
                new_index as i64 - h.new_index as i64,
            );
            h.old_index = old_index;
            h.new_index = new_index;
            for g in &mut h.groups {
                match g {
                    Group::Context {
                        old_index,
                        new_index,
                        ..
                    }
                    | Group::Change {
                        old_index,
                        new_index,
                        ..
                    } => {
                        *old_index = (*old_index as i64 + d_old).max(0) as u32;
                        *new_index = (*new_index as i64 + d_new).max(0) as u32;
                    }
                }
            }
        }
        // Pierre infers added/deleted from contents for non-git patches.
        if self.change == ChangeKind::Modified {
            if old.is_empty() && !new.is_empty() && self.hunks.iter().all(|h| h.deletions == 0) {
                self.change = ChangeKind::Added;
            } else if new.is_empty()
                && !old.is_empty()
                && self.hunks.iter().all(|h| h.additions == 0)
            {
                self.change = ChangeKind::Deleted;
            }
        }
        self
    }
}

/// 0-based index of a hunk side's first line. A zero count means the hunk inserts after line
/// `start`, so the next line's index is `start`.
pub(crate) fn first_index(start: u32, count: u32) -> u32 {
    if count == 0 {
        start
    } else {
        start.saturating_sub(1)
    }
}

/// FNV-1a of the path, salted when a patch repeats a path.
pub fn path_id(path: &str, salt: u32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path
        .bytes()
        .chain(salt.to_le_bytes().into_iter().filter(|_| salt != 0))
    {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
