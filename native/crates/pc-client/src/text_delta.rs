//! Port of `applyAssistantTextDelta` (`packages/ui/src/lib/pi/text-delta.ts`).
//!
//! Deltas are not always pure suffixes: replays and some providers send
//! cumulative snapshots or chunks that overlap the assembled tail. The inbox
//! folds adjacent deltas with these rules, exactly like `stream-cadence.ts`
//! `foldDeltas`, so a folded delta merges into the transcript the same way
//! the separate deltas would have.

/// Overlap search bound, so a long message cannot make each token O(n²).
pub const OVERLAP_BOUND: usize = 256;

/// `applyAssistantTextDelta(current, delta)`, returning the new text.
pub fn apply_text_delta(current: &str, delta: &str) -> String {
    let mut out = current.to_owned();
    apply_text_delta_in_place(&mut out, delta);
    out
}

/// Same rules, mutating `current` (amortised O(delta) for plain appends).
pub fn apply_text_delta_in_place(current: &mut String, delta: &str) {
    if delta.is_empty() {
        return;
    }
    if current.is_empty() || delta.starts_with(current.as_str()) {
        // Also covers `delta == current`.
        current.clear();
        current.push_str(delta);
        return;
    }
    if current.starts_with(delta) {
        return;
    }
    // JS compares UTF-16 code units; we compare on char boundaries, which
    // only differs for overlaps that would split a surrogate pair.
    let max = OVERLAP_BOUND.min(current.len()).min(delta.len());
    let mut len = max;
    while len > 0 {
        if delta.is_char_boundary(len) && current.ends_with(&delta[..len]) {
            current.push_str(&delta[len..]);
            return;
        }
        len -= 1;
    }
    current.push_str(delta);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_text_delta_ts() {
        assert_eq!(apply_text_delta("", "a"), "a");
        assert_eq!(apply_text_delta("a", ""), "a");
        assert_eq!(apply_text_delta("Let", "Let me"), "Let me");
        assert_eq!(apply_text_delta("Let me", "Let"), "Let me");
        assert_eq!(apply_text_delta("Let me look", "look at"), "Let me look at");
        assert_eq!(apply_text_delta("abc", "xyz"), "abcxyz");
        assert_eq!(apply_text_delta("same", "same"), "same");
        assert_eq!(apply_text_delta("héllo", "llo wörld"), "héllo wörld");
    }
}
