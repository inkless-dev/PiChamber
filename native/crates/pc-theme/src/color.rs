//! Colour values and the colour parser shared by the derivation (port of
//! `parseColor` in `contrast.ts`).

use crate::js;

/// An sRGB colour with straight (non-premultiplied) alpha, every channel in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    /// Builds a colour from 8-bit channels and a `0.0..=1.0` alpha.
    pub fn from_rgb8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: a.clamp(0.0, 1.0),
        }
    }

    /// Parses `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()` and `rgba()`
    /// exactly as `parseColor` in `contrast.ts` does. Channels above 255 are
    /// clamped as a browser would; anything else (including `var(...)`) is `None`.
    pub fn parse(value: &str) -> Option<Self> {
        let raw = Raw::parse(value)?;
        if [raw.r, raw.g, raw.b, raw.a].iter().any(|c| c.is_nan()) {
            return None;
        }
        let channel = |c: f64| (c.clamp(0.0, 255.0) / 255.0) as f32;
        Some(Self {
            r: channel(raw.r),
            g: channel(raw.g),
            b: channel(raw.b),
            a: raw.a.clamp(0.0, 1.0) as f32,
        })
    }

    /// `#rrggbb`, or `#rrggbbaa` when the colour is not opaque.
    pub fn to_hex(&self) -> String {
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b, a) = (byte(self.r), byte(self.g), byte(self.b), byte(self.a));
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

/// `parseColor`'s result: channels in `0..=255` (unclamped, possibly fractional), alpha `0..=1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Raw {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Raw {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let color = js::trim(value);
        if let Some(rest) = color.strip_prefix('#') {
            return parse_hex(rest);
        }
        parse_rgb_function(color)
    }

    /// `#rrggbb` from rounded channels (`toHex` in `contrast.ts`).
    pub(crate) fn to_hex(self) -> String {
        format!(
            "#{}{}{}",
            js::hex_byte(self.r),
            js::hex_byte(self.g),
            js::hex_byte(self.b)
        )
    }
}

fn parse_hex(rest: &str) -> Option<Raw> {
    let chars: Vec<char> = rest.chars().collect();
    let hex: Vec<char> = if chars.len() == 3 || chars.len() == 4 {
        chars.iter().flat_map(|&c| [c, c]).collect()
    } else {
        chars
    };
    if !(hex.len() == 6 || hex.len() == 8) || !hex.iter().all(char::is_ascii_hexdigit) {
        return None;
    }
    let byte = |i: usize| {
        f64::from(hex[i].to_digit(16).unwrap_or(0) * 16 + hex[i + 1].to_digit(16).unwrap_or(0))
    };
    Some(Raw {
        r: byte(0),
        g: byte(2),
        b: byte(4),
        a: if hex.len() == 8 { byte(6) / 255.0 } else { 1.0 },
    })
}

/// Hand-rolled equivalent of
/// `/^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+%?))?\s*\)$/i`.
/// Every quantifier in it is forced to its maximal run, so no backtracking is needed
/// beyond trying the optional alpha group first.
fn parse_rgb_function(color: &str) -> Option<Raw> {
    let mut cur = Cursor {
        chars: color.chars().collect(),
        pos: 0,
    };
    for expected in ['r', 'g', 'b'] {
        if !cur
            .next()
            .is_some_and(|c| c.eq_ignore_ascii_case(&expected))
        {
            return None;
        }
    }
    if cur.peek().is_some_and(|c| c.eq_ignore_ascii_case(&'a')) {
        cur.pos += 1;
    }
    if cur.next() != Some('(') {
        return None;
    }
    cur.run(js::is_js_space);
    let r = cur.number()?;
    cur.run1(|c| js::is_js_space(c) || c == ',')?;
    let g = cur.number()?;
    cur.run1(|c| js::is_js_space(c) || c == ',')?;
    let b = cur.number()?;

    let after_blue = cur.pos;
    let alpha = (|| {
        cur.run1(|c| js::is_js_space(c) || c == ',' || c == '/')?;
        let digits = cur.run1(|c| c.is_ascii_digit() || c == '.')?;
        let percent = cur.peek() == Some('%');
        if percent {
            cur.pos += 1;
        }
        cur.close()?;
        let value = js::parse_float_prefix(&digits);
        Some(if percent { value / 100.0 } else { value })
    })();
    let a = match alpha {
        Some(a) => a,
        None => {
            cur.pos = after_blue;
            cur.close()?;
            1.0
        }
    };
    // Math.min(1, Math.max(0, alpha)), NaN-propagating.
    let a = if a.is_nan() { a } else { a.clamp(0.0, 1.0) };
    Some(Raw { r, g, b, a })
}

struct Cursor {
    chars: Vec<char>,
    pos: usize,
}

impl Cursor {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.pos += 1;
        c
    }

    fn run(&mut self, pred: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(&pred) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn run1(&mut self, pred: impl Fn(char) -> bool) -> Option<String> {
        let s = self.run(pred);
        (!s.is_empty()).then_some(s)
    }

    fn number(&mut self) -> Option<f64> {
        self.run1(|c| c.is_ascii_digit() || c == '.')
            .map(|s| js::number(&s))
    }

    /// `\s*\)$`
    fn close(&mut self) -> Option<()> {
        self.run(js::is_js_space);
        (self.next() == Some(')') && self.pos == self.chars.len()).then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(s: &str) -> Option<(f64, f64, f64, f64)> {
        Raw::parse(s).map(|c| (c.r, c.g, c.b, c.a))
    }

    #[test]
    fn parses_hex_forms() {
        assert_eq!(raw("#fff"), Some((255.0, 255.0, 255.0, 1.0)));
        assert_eq!(raw(" #00000080 "), Some((0.0, 0.0, 0.0, 128.0 / 255.0)));
        assert_eq!(raw("#0000000050"), None);
        assert_eq!(raw("#ggg"), None);
    }

    #[test]
    fn parses_rgb_functions() {
        assert_eq!(raw("rgb(1, 2, 3)"), Some((1.0, 2.0, 3.0, 1.0)));
        assert_eq!(raw("RGBA(1 2 3 / 50%)"), Some((1.0, 2.0, 3.0, 0.5)));
        assert_eq!(raw("rgba(1,2,3,0.25 )"), Some((1.0, 2.0, 3.0, 0.25)));
        assert_eq!(raw("rgb(1 2 3 )"), Some((1.0, 2.0, 3.0, 1.0)));
        assert_eq!(raw("rgb(1 2 3 / )"), None);
        assert_eq!(raw("rgb(1 2)"), None);
        assert_eq!(raw("hsl(1 2 3)"), None);
    }

    #[test]
    fn public_rgba_round_trips() {
        let c = Rgba::parse("#18181d80").unwrap();
        assert_eq!(c.to_hex(), "#18181d80");
        assert_eq!(Rgba::parse("rgb(300 0 0)").unwrap().to_hex(), "#ff0000");
        assert_eq!(Rgba::parse("var(--x)"), None);
    }
}
