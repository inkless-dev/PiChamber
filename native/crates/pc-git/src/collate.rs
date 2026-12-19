//! The two string orders the React Git panel uses.
//!
//! - [`locale_cmp`] stands in for `a.localeCompare(b)` (ICU root collation),
//!   used to sort changed files and tree folders. It reproduces ICU's
//!   ordering for the characters that appear in paths: punctuation and
//!   symbols before digits before letters, letters compared without case
//!   first, then lowercase before uppercase. It is not a full UCA
//!   implementation: accents and non-ASCII punctuation fall back to code
//!   point order.
//! - [`js_default_cmp`] is `Array.prototype.sort()` with no comparator
//!   (UTF-16 code units), used for branch lists.

use std::cmp::Ordering;

/// ICU root order of ASCII punctuation and symbols (all sort before digits).
const ASCII_SYMBOL_ORDER: &str = "\t\n\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Primary weight: (class, value). Class 0 symbols, 1 digits, 2 letters,
/// 3 anything else.
fn primary(c: char) -> (u8, u32) {
    if let Some(pos) = ASCII_SYMBOL_ORDER.find(c) {
        return (0, pos as u32);
    }
    if c.is_ascii_digit() {
        return (1, c as u32);
    }
    if c.is_alphabetic() {
        let folded = c.to_lowercase().next().unwrap_or(c);
        return (2, folded as u32);
    }
    if c.is_ascii() {
        // Remaining ASCII controls: before everything visible.
        return (0, 0);
    }
    (3, c as u32)
}

/// Tertiary weight: lowercase (and uncased) before uppercase.
fn tertiary(c: char) -> u8 {
    u8::from(c.is_uppercase())
}

/// Approximation of `a.localeCompare(b)`; see the module docs.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    let primary_order = a.chars().map(primary).cmp(b.chars().map(primary));
    if primary_order != Ordering::Equal {
        return primary_order;
    }
    let tertiary_order = a.chars().map(tertiary).cmp(b.chars().map(tertiary));
    if tertiary_order != Ordering::Equal {
        return tertiary_order;
    }
    a.cmp(b)
}

/// `Array.prototype.sort()` order: UTF-16 code units.
pub fn js_default_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut items: Vec<&str>) -> Vec<&str> {
        items.sort_by(|a, b| locale_cmp(a, b));
        items
    }

    #[test]
    fn case_insensitive_first_then_lowercase_first() {
        assert_eq!(
            sorted(vec!["b.ts", "B.ts", "a.ts", "A.ts"]),
            vec!["a.ts", "A.ts", "b.ts", "B.ts"]
        );
        assert_eq!(sorted(vec!["Zeta", "alpha"]), vec!["alpha", "Zeta"]);
    }

    #[test]
    fn punctuation_before_digits_before_letters() {
        assert_eq!(
            sorted(vec!["a1", "a_", "aa", "a-"]),
            vec!["a_", "a-", "a1", "aa"]
        );
        // `.` sorts before `/` so a file beats a same-named folder's children.
        assert_eq!(
            sorted(vec!["src/x.ts", "src.ts"]),
            vec!["src.ts", "src/x.ts"]
        );
    }

    #[test]
    fn js_default_is_code_unit_order() {
        let mut items = vec!["feat-b", "Main", "feat-a"];
        items.sort_by(|a, b| js_default_cmp(a, b));
        assert_eq!(items, vec!["Main", "feat-a", "feat-b"]);
    }
}
