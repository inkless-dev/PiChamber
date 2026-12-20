//! Typeahead for open lists (`useTypeahead` in base-ui's `floating-ui-react`, which base-ui's
//! Select uses): typed characters gather into a string that moves the highlight to the next
//! item starting with it; the string resets 750 ms after the last key. Repeating the first
//! letter cycles through the items that start with it, unless a label repeats its first
//! letter ("llama").

use std::time::{Duration, Instant};

/// `resetMs`.
pub const RESET: Duration = Duration::from_millis(750);

#[derive(Debug, Default, Clone)]
pub struct Typeahead {
    string: String,
    /// `prevIndexRef`: the search starts after it.
    prev: Option<usize>,
    /// `matchIndexRef`.
    matched: Option<usize>,
    /// When the last key came; the string resets [`RESET`] after it.
    last: Option<Instant>,
}

/// `getMatchingIndex`: the first label from `start` on (wrapping) that starts with `string`.
fn matching(labels: &[String], string: &str, start: usize) -> Option<usize> {
    if labels.is_empty() {
        return None;
    }
    let lower = string.to_lowercase();
    (0..labels.len())
        .map(|offset| (start + offset) % labels.len())
        .find(|&i| labels[i].to_lowercase().starts_with(&lower))
}

impl Typeahead {
    /// The list opened or closed: a new session starts from the selection.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Typing in progress: a Space continues the string instead of picking.
    pub fn typing(&self, now: Instant) -> bool {
        !self.string.is_empty() && self.last.is_some_and(|at| now < at + RESET)
    }

    /// A typed character (`key_char`, `" "` for Space). `None` when it is not the typeahead's
    /// (not one character, or a Space with nothing typed); else the item to highlight, if any.
    pub fn key(
        &mut self,
        ch: &str,
        labels: &[String],
        selected: Option<usize>,
        active: Option<usize>,
        now: Instant,
    ) -> Option<Option<usize>> {
        if ch.chars().count() != 1 {
            return None;
        }
        // The reset timer, run late.
        if self.last.is_some_and(|at| now >= at + RESET) {
            self.string.clear();
            self.prev = self.matched;
        }
        if self.string.is_empty() && ch == " " {
            return None;
        }
        let new_session = self.string.is_empty();
        if new_session {
            self.prev = selected.or(active);
        }
        let rapid = labels.iter().all(|t| {
            let mut c = t.chars().flat_map(char::to_lowercase);
            c.next() != c.next()
        });
        if rapid && self.string == ch {
            self.string.clear();
            self.prev = self.matched;
        }
        self.string.push_str(ch);
        self.last = Some(now);
        let prev = if new_session {
            selected.or(active)
        } else {
            self.prev
        };
        // `(prevIndex ?? 0) + 1`, with -1 for no selection.
        let start = match (new_session, prev) {
            (_, Some(i)) => i + 1,
            (true, None) => 0,
            (false, None) => 1,
        };
        match matching(labels, &self.string, start) {
            Some(i) => {
                self.matched = Some(i);
                Some(Some(i))
            }
            None => {
                if ch != " " {
                    self.string.clear();
                }
                Some(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_string_finds_the_next_item_after_the_selection() {
        let l = labels(&["main", "feature/a", "fix/b", "feature/c"]);
        let mut t = Typeahead::default();
        let now = Instant::now();
        assert_eq!(t.key("f", &l, Some(1), None, now), Some(Some(2)));
        assert_eq!(t.key("e", &l, Some(1), None, now), Some(Some(3)));
        // No match: the string starts over.
        assert_eq!(t.key("z", &l, Some(1), None, now), Some(None));
        assert!(!t.typing(now));
    }

    #[test]
    fn the_same_letter_cycles() {
        let l = labels(&["apple", "avocado", "banana", "apricot"]);
        let mut t = Typeahead::default();
        let now = Instant::now();
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(0)));
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(1)));
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(3)));
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(0)));
    }

    #[test]
    fn a_doubled_first_letter_turns_cycling_off() {
        let l = labels(&["aaron", "abe", "ann"]);
        let mut t = Typeahead::default();
        let now = Instant::now();
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(0)));
        // "aa" matches "aaron" only.
        assert_eq!(t.key("a", &l, None, None, now), Some(Some(0)));
    }

    #[test]
    fn space_continues_a_string_and_the_string_resets() {
        let l = labels(&["Don't work in a folder", "demo repo", "demo-tools"]);
        let mut t = Typeahead::default();
        let now = Instant::now();
        assert_eq!(t.key(" ", &l, Some(0), None, now), None);
        assert_eq!(t.key("d", &l, Some(0), None, now), Some(Some(1)));
        assert!(t.typing(now));
        for ch in ["e", "m", "o", " "] {
            assert_eq!(t.key(ch, &l, Some(0), None, now), Some(Some(1)));
        }
        let later = now + RESET;
        assert!(!t.typing(later));
        // A new session starts after the selection again.
        assert_eq!(t.key("d", &l, Some(0), None, later), Some(Some(1)));
    }

    #[test]
    fn case_is_ignored() {
        let l = labels(&["Main", "dev"]);
        let mut t = Typeahead::default();
        assert_eq!(t.key("M", &l, None, None, Instant::now()), Some(Some(0)));
    }
}
