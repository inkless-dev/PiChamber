//! JavaScript semantics the TypeScript theme code relies on.
//!
//! The derivation must reproduce the React app's output string-for-string, so the
//! number and string built-ins it uses (`parseInt`, `Math.round`, `>>`,
//! `Number.prototype.toString`, truthiness, template interpolation) are mirrored
//! here rather than replaced by their idiomatic Rust counterparts.

use serde_json::Value;

/// `ch` matches the JS `\s` class / `String.prototype.trim` whitespace set.
pub(crate) fn is_js_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{feff}'
}

/// `String.prototype.trim`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `Math.round`: halves round toward +Infinity.
pub(crate) fn round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// `Number.parseInt(s, 16)`. Returns `NaN` when no hex digit leads the string.
pub(crate) fn parse_int_hex(s: &str) -> f64 {
    let s = s.trim_start_matches(is_js_space);
    let (negative, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    let digits: Vec<u32> = s.chars().map_while(|c| c.to_digit(16)).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    // Exact up to 32 digits, then rounded once to f64, as V8 does for radix 16.
    let mut value: u128 = 0;
    for d in digits {
        value = value.saturating_mul(16).saturating_add(u128::from(d));
    }
    let value = value as f64;
    if negative { -value } else { value }
}

/// `Number.parseFloat` restricted to what the colour regexes let through
/// (`[\d.]+`): the longest `digits[.digits]` prefix.
pub(crate) fn parse_float_prefix(s: &str) -> f64 {
    let mut end = 0;
    let mut seen_dot = false;
    let mut seen_digit = false;
    for (i, c) in s.char_indices() {
        match c {
            '0'..='9' => seen_digit = true,
            '.' if !seen_dot => seen_dot = true,
            _ => break,
        }
        end = i + c.len_utf8();
    }
    if !seen_digit {
        return f64::NAN;
    }
    let text = s[..end].trim_end_matches('.');
    let text = if text.starts_with('.') {
        format!("0{text}")
    } else {
        text.to_owned()
    };
    text.parse().unwrap_or(f64::NAN)
}

/// `Number(s)` for strings made of digits and dots.
pub(crate) fn number(s: &str) -> f64 {
    let s = trim(s);
    if s.is_empty() {
        return 0.0;
    }
    if !s.contains(|c: char| c.is_ascii_digit()) || s.matches('.').count() > 1 {
        return f64::NAN;
    }
    if !s.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return f64::NAN;
    }
    let text = s.trim_end_matches('.');
    let text = if text.starts_with('.') {
        format!("0{text}")
    } else {
        text.to_owned()
    };
    text.parse().unwrap_or(f64::NAN)
}

/// The ECMAScript `ToInt32` conversion that `>>` and `&` apply first.
pub(crate) fn to_int32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    let m = x.trunc().rem_euclid(4_294_967_296.0);
    let m = if m >= 2_147_483_648.0 {
        m - 4_294_967_296.0
    } else {
        m
    };
    m as i32
}

/// `Number.prototype.toString(16)` for the integral (or `NaN`) values the
/// theme code formats.
pub(crate) fn hex_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    let magnitude = x.abs().trunc();
    if magnitude < 1.8e19 {
        format!("{sign}{:x}", magnitude as u64)
    } else {
        format!("{sign}{:x}", magnitude as u128)
    }
}

/// `Math.round(x).toString(16).padStart(2, '0')`.
pub(crate) fn hex_byte(x: f64) -> String {
    format!("{:0>2}", hex_string(round(x)))
}

/// `String(x)` for a number, as template literals interpolate it.
pub(crate) fn number_string(x: f64) -> String {
    if x == 0.0 {
        return "0".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let abs = x.abs();
    if (1e-7..1e21).contains(&abs) || x.is_nan() {
        return format!("{x}");
    }
    // JS switches to exponent form outside [1e-7, 1e21).
    let s = format!("{x:e}");
    match s.split_once('e') {
        Some((mantissa, exp)) if !exp.starts_with('-') => format!("{mantissa}e+{exp}"),
        _ => s,
    }
}

/// `Math.min(...values)`: any `NaN` wins.
pub(crate) fn min(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut out = f64::INFINITY;
    for v in values {
        if v.is_nan() {
            return f64::NAN;
        }
        if v < out {
            out = v;
        }
    }
    out
}

/// JS truthiness of a JSON value.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `obj?.[key]`: a property of an object value, `None` for anything else.
pub(crate) fn get<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    match value {
        Some(Value::Object(map)) => map.get(key),
        _ => None,
    }
}

/// The value of `a || ...` when `a` is truthy, stringified for a template.
pub(crate) fn truthy_string(value: Option<&Value>) -> Option<String> {
    value.filter(|v| truthy(v)).map(stringify)
}

/// `${value}` for a JSON value.
pub(crate) fn stringify(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (_, Some(u)) => u.to_string(),
            _ => number_string(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    stringify(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_like_math_round() {
        assert_eq!(round(0.5), 1.0);
        assert_eq!(round(-0.5), 0.0);
        assert_eq!(round(2.4999), 2.0);
        assert_eq!(round(38.25), 38.0);
    }

    #[test]
    fn parse_int_matches_js() {
        assert_eq!(parse_int_hex("ff"), 255.0);
        assert_eq!(parse_int_hex("12zz"), 18.0);
        assert!(parse_int_hex("zz").is_nan());
        assert_eq!(parse_int_hex("0x10"), 16.0);
        assert_eq!(parse_int_hex("dcdce080"), 3_705_462_912.0);
    }

    #[test]
    fn int32_wraps() {
        assert_eq!(to_int32(3_705_462_912.0) >> 16, -8996);
        assert_eq!(to_int32(f64::NAN), 0);
    }

    #[test]
    fn numbers_format_like_js() {
        assert_eq!(number_string(0.15), "0.15");
        assert_eq!(number_string(255.0), "255");
        assert_eq!(number_string(-0.0), "0");
        assert_eq!(number_string(1e21), "1e+21");
        assert!(number("1.2.3").is_nan());
        assert_eq!(number(".5"), 0.5);
        assert_eq!(parse_float_prefix("50%"), 50.0);
        assert_eq!(parse_float_prefix("1.2.3"), 1.2);
    }
}
