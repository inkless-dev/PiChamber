//! `MiddleTruncate`: single-line text that elides the middle ("pichamber/serv…playwright")
//! instead of the end, with `splitMiddleTruncation` (`lib/middleTruncation.ts`) choosing the
//! tail that always shows. The head is cut at its last whole glyph with the ellipsis flush
//! against the tail, which is what GPUI's end truncation of the head does.

use gpui_kit::{Div, ParentElement, Styled, div};

/// Tail kept whole after the ellipsis.
const DEFAULT_TAIL_LENGTH: usize = 10;
const MAX_SEGMENT_TAIL_LENGTH: usize = 16;
const MIN_WORD_TAIL_LENGTH: usize = 4;

fn is_separator(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | '/')
}

/// `splitMiddleTruncation`: a head that may be cut and a tail that always shows, or `None`
/// when the value is too short to split. Works on chars, so a cut never splits one.
pub fn split_middle_truncation(value: &str) -> Option<(String, String)> {
    let chars: Vec<char> = value.chars().collect();
    let len = chars.len();
    let mut tail_length = DEFAULT_TAIL_LENGTH;
    if let Some(last_slash) = chars.iter().rposition(|&c| c == '/')
        && last_slash > 0
        && last_slash < len - 1
    {
        let segment = len - last_slash - 1;
        if (MIN_WORD_TAIL_LENGTH..=MAX_SEGMENT_TAIL_LENGTH).contains(&segment) {
            tail_length = segment;
        }
    }
    if len <= tail_length + 4 {
        return None;
    }
    let mut cut = len - tail_length;
    let starts_word = |i: usize| i > 0 && chars.get(i - 1).copied().is_some_and(is_separator);
    if !starts_word(cut) {
        // Prefer a shorter tail that starts on a word, then a longer one; keep the fixed cut
        // when no separator is close.
        let mut snapped = None;
        let mut i = cut + 1;
        while i + MIN_WORD_TAIL_LENGTH <= len {
            if starts_word(i) {
                snapped = Some(i);
                break;
            }
            i += 1;
        }
        if snapped.is_none() {
            let floor = len.saturating_sub(MAX_SEGMENT_TAIL_LENGTH);
            let mut i = cut.saturating_sub(1);
            while i >= floor && i > 4 {
                if starts_word(i) {
                    snapped = Some(i);
                    break;
                }
                i -= 1;
            }
        }
        if let Some(s) = snapped {
            cut = s;
        }
    }
    Some((chars[..cut].iter().collect(), chars[cut..].iter().collect()))
}

/// The element: `inline-flex min-w-0 max-w-full overflow-hidden whitespace-nowrap`, the head
/// shrinking with an end ellipsis and the tail kept whole. Short values truncate at the end.
pub fn middle_truncate(value: impl Into<String>) -> Div {
    let value = value.into();
    let row = div()
        .flex()
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .whitespace_nowrap();
    match split_middle_truncation(&value) {
        Some((head, tail)) => row
            .child(div().min_w_0().truncate().child(head))
            .child(div().flex_none().child(tail)),
        None => row.child(div().min_w_0().truncate().child(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tail(v: &str) -> Option<String> {
        split_middle_truncation(v).map(|(_, t)| t)
    }

    #[test]
    fn keeps_a_short_last_path_segment_whole() {
        assert_eq!(
            split_middle_truncation("pichamber/server-browser-playwright"),
            Some(("pichamber/server-browser-".into(), "playwright".into()))
        );
        assert_eq!(tail("fix/165-subagent-session").as_deref(), Some("session"));
    }

    #[test]
    fn starts_a_long_tail_on_a_word_boundary() {
        assert_eq!(
            tail("feature/make-the-sidebar-cards-readable").as_deref(),
            Some("readable")
        );
    }

    #[test]
    fn keeps_a_fixed_tail_when_there_is_no_separator_nearby() {
        assert_eq!(
            tail("abcdefghijklmnopqrstuvwxyz").as_deref(),
            Some("qrstuvwxyz")
        );
    }

    #[test]
    fn leaves_short_values_alone() {
        assert_eq!(split_middle_truncation("main"), None);
        assert_eq!(split_middle_truncation("feature/x"), None);
    }

    #[test]
    fn never_splits_a_char() {
        let v = format!("feature/{}", "\u{1f680}".repeat(18));
        let (head, tail) = split_middle_truncation(&v).unwrap();
        assert_eq!(format!("{head}{tail}"), v);
        assert!(tail.chars().all(|c| c == '\u{1f680}'));
    }
}
