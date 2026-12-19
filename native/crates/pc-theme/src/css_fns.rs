//! The string colour helpers private to `CSSVariableGenerator`
//! (`hexToRgb`, `opacity`, `removeTransparency`, `addTransparency`, `darken`,
//! `lighten`, `adjustHue`, `emphasize`, `kebabCase`), ported with their quirks:
//! `darken`/`lighten` read the whole hex string through `parseInt` and `>>`,
//! so 3-, 8- and 10-digit inputs produce the same odd results they do in the app.

use crate::js;

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

fn slice(c: &[char], start: usize, end: usize) -> String {
    c[start.min(c.len())..end.min(c.len())].iter().collect()
}

/// `hexToRgb`: `"r g b"` for a hex colour, `None` otherwise.
pub(crate) fn hex_to_rgb(value: &str) -> Option<String> {
    let rest = js::trim(value).strip_prefix('#')?;
    let mut hex = chars(rest);
    if hex.len() == 3 || hex.len() == 4 {
        hex = hex.iter().flat_map(|&c| [c, c]).collect();
    }
    if hex.len() == 8 {
        hex.truncate(6);
    }
    if hex.len() != 6 {
        return None;
    }
    let int = js::parse_int_hex(&hex.iter().collect::<String>());
    if int.is_nan() {
        return None;
    }
    let int = js::to_int32(int);
    Some(format!(
        "{} {} {}",
        (int >> 16) & 255,
        (int >> 8) & 255,
        int & 255
    ))
}

/// `opacity(color, alpha)`.
pub(crate) fn opacity(color: &str, alpha: f64) -> String {
    if color.starts_with('#') {
        let c = chars(color);
        if c.len() == 9 {
            let own = js::parse_int_hex(&slice(&c, 7, 9)) / 255.0;
            return format!("{}{}", slice(&c, 0, 7), js::hex_byte(own * alpha * 255.0));
        }
        return format!("{color}{}", js::hex_byte(alpha * 255.0));
    }
    if color.starts_with("rgb") {
        return color.replacen("rgb", "rgba", 1).replacen(
            ')',
            &format!(", {})", js::number_string(alpha)),
            1,
        );
    }
    color.to_owned()
}

/// `removeTransparency(color)`.
pub(crate) fn remove_transparency(color: &str) -> String {
    if color.starts_with('#') {
        let c = chars(color);
        return match c.len() {
            9 => slice(&c, 0, 7),
            5 => slice(&c, 0, 4),
            _ => color.to_owned(),
        };
    }
    if color.starts_with("rgba") {
        let s = color.replacen("rgba", "rgb", 1);
        // .replace(/,\s*[\d.]+\)$/, ')')
        for (i, _) in s.match_indices(',') {
            let rest = s[i + 1..].trim_start_matches(js::is_js_space);
            if let Some(num) = rest.strip_suffix(')')
                && !num.is_empty()
                && num.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
            {
                return format!("{})", &s[..i]);
            }
        }
        return s;
    }
    color.to_owned()
}

/// `addTransparency(color, opacity)`.
pub(crate) fn add_transparency(color: &str, opacity: f64) -> String {
    if let Some(rest) = color.strip_prefix('#') {
        let hex = chars(rest);
        let channel = |a: usize, b: usize| js::number_string(js::parse_int_hex(&slice(&hex, a, b)));
        let doubled = |i: usize| js::number_string(js::parse_int_hex(&format!("{0}{0}", hex[i])));
        let alpha = js::number_string(opacity);
        if hex.len() == 3 {
            return format!(
                "rgba({}, {}, {}, {alpha})",
                doubled(0),
                doubled(1),
                doubled(2)
            );
        }
        if hex.len() == 6 {
            return format!(
                "rgba({}, {}, {}, {alpha})",
                channel(0, 2),
                channel(2, 4),
                channel(4, 6)
            );
        }
    }
    if color.starts_with("rgb") {
        return color.replacen("rgb", "rgba", 1).replacen(
            ')',
            &format!(", {})", js::number_string(opacity)),
            1,
        );
    }
    color.to_owned()
}

fn shift(color: &str, percent: f64, sign: f64) -> String {
    let Some(rest) = color.strip_prefix('#') else {
        return color.to_owned();
    };
    let num = js::to_int32(js::parse_int_hex(rest));
    let amt = js::round(2.55 * percent);
    let clamp = |v: f64| {
        if v < 255.0 {
            if v < 0.0 { 0.0 } else { v }
        } else {
            255.0
        }
    };
    let r = clamp(f64::from(num >> 16) + sign * amt);
    let g = clamp(f64::from((num >> 8) & 0xff) + sign * amt);
    let b = clamp(f64::from(num & 0xff) + sign * amt);
    format!("#{:06x}", (r * 65536.0 + g * 256.0 + b) as u32)
}

pub(crate) fn darken(color: &str, percent: f64) -> String {
    shift(color, percent, -1.0)
}

pub(crate) fn lighten(color: &str, percent: f64) -> String {
    shift(color, percent, 1.0)
}

/// `adjustHue` is a lighten in the app, not a hue rotation.
pub(crate) fn adjust_hue(color: &str, degrees: f64) -> String {
    lighten(color, degrees / 10.0)
}

pub(crate) fn emphasize(color: &str) -> String {
    lighten(color, 15.0)
}

/// `str.replace(/([a-z])([A-Z])/g, '$1-$2').toLowerCase()`.
pub(crate) fn kebab_case(s: &str) -> String {
    let c = chars(s);
    let mut out = String::with_capacity(s.len() + 4);
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_lowercase() && c.get(i + 1).is_some_and(char::is_ascii_uppercase) {
            out.push(c[i]);
            out.push('-');
            out.push(c[i + 1]);
            i += 2;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_to_rgb_forms() {
        assert_eq!(hex_to_rgb("#0b0b0e").as_deref(), Some("11 11 14"));
        assert_eq!(hex_to_rgb("#fff8").as_deref(), Some("255 255 255"));
        assert_eq!(hex_to_rgb("#0000000050"), None);
        assert_eq!(hex_to_rgb("rgb(1 2 3)"), None);
    }

    #[test]
    fn opacity_quirks() {
        assert_eq!(opacity("#aabbcc", 0.5), "#aabbcc80");
        assert_eq!(opacity("#aabbcc80", 0.5), "#aabbcc40");
        assert_eq!(opacity("#0000000050", 0.8), "#0000000050cc");
        assert_eq!(opacity("rgb(1, 2, 3)", 0.7), "rgba(1, 2, 3, 0.7)");
        assert_eq!(opacity("var(--x)", 0.7), "var(--x)");
    }

    #[test]
    fn transparency_round_trip() {
        assert_eq!(remove_transparency("#34d39920"), "#34d399");
        assert_eq!(remove_transparency("rgba(1, 2, 3, 0.5)"), "rgb(1, 2, 3)");
        assert_eq!(
            add_transparency("#34d399", 0.15),
            "rgba(52, 211, 153, 0.15)"
        );
        assert_eq!(add_transparency("#fff", 0.15), "rgba(255, 255, 255, 0.15)");
        assert_eq!(add_transparency("#ffffff20ab", 0.15), "#ffffff20ab");
    }

    #[test]
    fn darken_and_lighten_match_js() {
        assert_eq!(darken("#808080", 10.0), "#666666");
        assert_eq!(lighten("#f0f0f0", 10.0), "#ffffff");
        // 8-digit input: parseInt reads 32 bits, `>> 16` goes negative.
        assert_eq!(darken("#dcdce080", 10.0), "#00c666");
        // 3-digit input is read as 0x000FFF.
        assert_eq!(lighten("#FFF", 10.0), "#1a29ff");
    }

    #[test]
    fn kebab() {
        assert_eq!(kebab_case("keywordReturn"), "keyword-return");
        assert_eq!(kebab_case("aBC"), "a-bc");
        assert_eq!(kebab_case("aBcD"), "a-bc-d");
    }
}
