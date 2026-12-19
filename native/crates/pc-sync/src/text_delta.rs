//! Port of `packages/ui/src/lib/pi/text-delta.ts` (`applyAssistantTextDelta`).
//!
//! Providers and replay paths do not always send pure suffixes. A chunk may be
//! a cumulative snapshot of the whole text, or overlap the tail already
//! assembled. Blind concatenation would produce "LetLet me look me look".
//!
//! Every outcome is either "no change" or "append": the merged text always
//! starts with the current text. That is what lets the pacer prove
//! append-only growth for deltas; only `assistant.message.end` canonical text
//! and hydration can rewrite a part.

/// Overlap search bound, as in TypeScript. TypeScript counts UTF-16 units;
/// this counts bytes (and only cuts on char boundaries). The two agree for
/// ASCII and differ only for overlaps longer than the bound.
pub const OVERLAP_BOUND: usize = 256;

/// NOTE(diff): the least evidence for the two weak rules: "the current text already starts with
/// the delta" (a stale snapshot) and "the delta overlaps the tail". TypeScript accepts a 1-byte
/// match, so a real suffix that happens to repeat the last character (`"foo *"` + `"*bold"`) or
/// to equal the text's first word (`"The cat. "` + `"The"`) loses bytes mid-stream until
/// `message.end` rewrites the part; with paced reveal that rewrite is a visible jump. Replayed
/// windows and stale snapshots are always longer than this.
pub const MIN_HEURISTIC_MATCH: usize = 8;

/// How a delta merges into the current text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge<'a> {
    /// The text stays as it is (empty, identical, or stale shorter snapshot).
    Unchanged,
    /// Push this suffix onto the current text.
    Append(&'a str),
}

/// Classify `delta` against `current` without allocating.
pub fn merge_delta<'a>(current: &str, delta: &'a str) -> Merge<'a> {
    if delta.is_empty() || delta == current {
        return Merge::Unchanged;
    }
    if current.is_empty() {
        return Merge::Append(delta);
    }
    if let Some(rest) = delta.strip_prefix(current) {
        return Merge::Append(rest);
    }
    if delta.len() >= MIN_HEURISTIC_MATCH && current.starts_with(delta) {
        return Merge::Unchanged;
    }
    let max = OVERLAP_BOUND.min(current.len()).min(delta.len());
    for length in (MIN_HEURISTIC_MATCH..=max).rev() {
        if delta.is_char_boundary(length) && current.ends_with(&delta[..length]) {
            return Merge::Append(&delta[length..]);
        }
    }
    Merge::Append(delta)
}

/// `applyAssistantTextDelta(current, delta)`.
pub fn apply_assistant_text_delta(current: &str, delta: &str) -> String {
    match merge_delta(current, delta) {
        Merge::Unchanged => current.to_owned(),
        Merge::Append(suffix) => {
            let mut text = String::with_capacity(current.len() + suffix.len());
            text.push_str(current);
            text.push_str(suffix);
            text
        }
    }
}

/// Merge in place. Returns true when the text grew.
pub fn push_delta(current: &mut String, delta: &str) -> bool {
    match merge_delta(current, delta) {
        Merge::Unchanged => false,
        Merge::Append(suffix) => {
            if suffix.is_empty() {
                return false;
            }
            current.push_str(suffix);
            true
        }
    }
}
