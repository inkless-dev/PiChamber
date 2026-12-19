//! `String.prototype.localeCompare` stand-in for entry names.
//!
//! The React tree sorts siblings with `a.name.localeCompare(b.name)`
//! (ICU root collation). This reproduces that order for the characters
//! found in file names: punctuation and symbols before digits before
//! letters, letters compared without case first, then lowercase before
//! uppercase. Accents and non-ASCII punctuation fall back to code point
//! order (not a full UCA implementation). Same rules as `pc-git`'s
//! `collate`, kept local so this crate has no sibling dependency.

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
        return (0, 0);
    }
    (3, c as u32)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_first_then_lowercase_first() {
        let mut items = vec!["b.ts", "B.ts", "a.ts", "A.ts"];
        items.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(items, vec!["a.ts", "A.ts", "b.ts", "B.ts"]);
    }

    #[test]
    fn punctuation_before_digits_before_letters() {
        let mut items = vec!["a1", "a_", "aa", "a-"];
        items.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(items, vec!["a_", "a-", "a1", "aa"]);
    }
}
