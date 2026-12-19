//! JavaScript string semantics the React parsers rely on: UTF-16 lengths,
//! `trim()`, `\s`, `Number(string)` and `stripAnsi`. Kept in one place so the
//! block, action and dialog rules cut text at exactly the same places.

use serde_json::{Map, Value};

/// `asRecord`: an object, not an array or null.
pub(crate) fn as_record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// `asString`.
pub(crate) fn as_string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

/// `finite`: a JSON number (always finite on the wire).
pub(crate) fn finite(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

/// JS `\s` (and `String.prototype.trim`): `WhiteSpace` plus `LineTerminator`.
/// Differs from `char::is_whitespace` on U+0085 (not JS space) and U+FEFF.
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// `value.length`: UTF-16 code units.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// `value.slice(0, max)`: the longest prefix of at most `max` UTF-16 units.
/// A surrogate pair that would be cut in half is dropped whole (JS would keep
/// a lone surrogate, which a Rust string cannot hold).
pub(crate) fn slice_utf16(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..index];
        }
    }
    text
}

/// `value.length > max ? value.slice(0, max) : value`.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    slice_utf16(text, max).to_owned()
}

/// `clip` of `extension-blocks.ts`: collapse whitespace runs to one space,
/// trim, `None` when empty, and cut to `max` UTF-16 units with a trailing `…`.
pub(crate) fn clip(value: Option<&str>, max: usize) -> Option<String> {
    let value = value?;
    let mut collapsed = String::with_capacity(value.len());
    let mut in_space = false;
    for c in value.chars() {
        if is_js_space(c) {
            in_space = true;
            continue;
        }
        if in_space && !collapsed.is_empty() {
            collapsed.push(' ');
        }
        in_space = false;
        collapsed.push(c);
    }
    if collapsed.is_empty() {
        return None;
    }
    if utf16_len(&collapsed) > max {
        let mut cut = slice_utf16(&collapsed, max.saturating_sub(1)).to_owned();
        cut.push('…');
        return Some(cut);
    }
    Some(collapsed)
}

/// `Math.round`: halves go toward +infinity.
pub(crate) fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `Number(text)` for the strings a form field can hold: `NaN` for anything
/// JavaScript would not read as a number.
pub(crate) fn js_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix_digits = |prefix: &[&str], radix: u32| {
        prefix
            .iter()
            .find_map(|p| text.strip_prefix(p))
            .map(|digits| {
                if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                    return f64::NAN;
                }
                digits.chars().fold(0.0, |acc, c| {
                    acc * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
                })
            })
    };
    if let Some(n) = radix_digits(&["0x", "0X"], 16)
        .or_else(|| radix_digits(&["0o", "0O"], 8))
        .or_else(|| radix_digits(&["0b", "0B"], 2))
    {
        return n;
    }
    match text {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // Rust also parses `inf`, `nan` and `infinity`; JavaScript does not.
    let numeric = text
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    if !numeric {
        return f64::NAN;
    }
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// `stripAnsi` of `lib/pi/ansi.ts`: CSI, OSC, APC and two-character escapes.
pub(crate) fn strip_ansi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{1b}'
            && let Some(len) = escape_len(&chars[i + 1..])
        {
            i += 1 + len;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Length after the ESC of the escape sequence at the start of `rest`.
fn escape_len(rest: &[char]) -> Option<usize> {
    let first = *rest.first()?;
    // Alternatives are tried in the regex's order.
    if first == '[' {
        let mut at = 1;
        while rest.get(at).is_some_and(|c| ('0'..='?').contains(c)) {
            at += 1;
        }
        while rest.get(at).is_some_and(|c| (' '..='/').contains(c)) {
            at += 1;
        }
        if rest.get(at).is_some_and(|c| ('@'..='~').contains(c)) {
            return Some(at + 1);
        }
    }
    if first == ']' || first == '_' {
        let mut at = 1;
        while rest
            .get(at)
            .is_some_and(|c| *c != '\u{7}' && *c != '\u{1b}')
        {
            at += 1;
        }
        match rest.get(at) {
            Some('\u{7}') => return Some(at + 1),
            Some('\u{1b}') if rest.get(at + 1) == Some(&'\\') => return Some(at + 2),
            _ => {}
        }
    }
    if matches!(first, 'P' | 'X' | '^' | '_') {
        let mut at = 1;
        while rest.get(at).is_some_and(|c| *c != '\u{1b}') {
            at += 1;
        }
        if rest.get(at) == Some(&'\u{1b}') && rest.get(at + 1) == Some(&'\\') {
            return Some(at + 2);
        }
    }
    if ('@'..='Z').contains(&first) || ('\\'..='_').contains(&first) {
        return Some(1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_collapses_trims_and_cuts_in_utf16_units() {
        assert_eq!(clip(Some("  a \n\t b  "), 80).as_deref(), Some("a b"));
        assert_eq!(clip(Some(" \u{a0} "), 80), None);
        assert_eq!(clip(Some("abcdef"), 4).as_deref(), Some("abc…"));
        assert_eq!(clip(Some("abcd"), 4).as_deref(), Some("abcd"));
        // An astral character is two units: "a😀" is 3 units, fits 3 but cuts at 2.
        assert_eq!(clip(Some("a😀"), 3).as_deref(), Some("a😀"));
        assert_eq!(clip(Some("a😀b"), 3).as_deref(), Some("a…"));
        assert_eq!(clip(None, 3), None);
    }

    #[test]
    fn trim_and_space_follow_javascript() {
        assert_eq!(js_trim("\u{feff} x \u{2028}"), "x");
        assert_eq!(js_trim("\u{85}x"), "\u{85}x");
    }

    #[test]
    fn number_matches_javascript() {
        assert_eq!(js_number("12"), 12.0);
        assert_eq!(js_number("  "), 0.0);
        assert_eq!(js_number(" 1e3 "), 1000.0);
        assert_eq!(js_number(".5"), 0.5);
        assert_eq!(js_number("0x10"), 16.0);
        assert!(js_number("abc").is_nan());
        assert!(js_number("inf").is_nan());
        assert!(js_number("1_0").is_nan());
        assert!(js_number("Infinity").is_infinite());
    }

    #[test]
    fn strips_ansi_like_the_regex() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m"), "red");
        assert_eq!(
            strip_ansi("a\u{1b}]8;;http://x\u{7}link\u{1b}]8;;\u{7}"),
            "alink"
        );
        assert_eq!(strip_ansi("\u{1b}Mx"), "x");
        assert_eq!(strip_ansi("lone \u{1b}"), "lone \u{1b}");
    }

    #[test]
    fn round_halves_go_up() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-0.5), 0.0);
        assert_eq!(js_round(1.4), 1.0);
    }
}
