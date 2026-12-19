//! WCAG contrast helpers (port of `packages/ui/src/lib/theme/contrast.ts`).
//!
//! Themes choose their own text colours; the derivation uses these to hold
//! secondary text to a readable floor without touching colours that already meet it.

use crate::color::Raw;
use crate::js;

/// WCAG AA for body text.
pub const MIN_TEXT_CONTRAST: f64 = 4.5;

/// Flattens a translucent colour onto an opaque backdrop.
fn composite(color: Raw, backdrop: Raw) -> Raw {
    Raw {
        r: color.r * color.a + backdrop.r * (1.0 - color.a),
        g: color.g * color.a + backdrop.g * (1.0 - color.a),
        b: color.b * color.a + backdrop.b * (1.0 - color.a),
        a: 1.0,
    }
}

/// Mixes in 8-bit steps, so the ratio checked is the ratio of the hex emitted.
fn mix(from: Raw, to: Raw, amount: f64) -> Raw {
    Raw {
        r: js::round(from.r + (to.r - from.r) * amount),
        g: js::round(from.g + (to.g - from.g) * amount),
        b: js::round(from.b + (to.b - from.b) * amount),
        a: 1.0,
    }
}

/// WCAG relative luminance of 0-255 sRGB channels.
pub fn relative_luminance(r: f64, g: f64, b: f64) -> f64 {
    let channel = |value: f64| {
        let c = value / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn luminance(c: Raw) -> f64 {
    relative_luminance(c.r, c.g, c.b)
}

fn ratio(a: Raw, b: Raw) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (light, dark) = if la >= lb { (la, lb) } else { (lb, la) };
    (light + 0.05) / (dark + 0.05)
}

/// The lowest contrast `color` has against any of `surfaces`.
fn worst_ratio(color: Raw, surfaces: &[Raw]) -> f64 {
    js::min(surfaces.iter().map(|&s| ratio(composite(color, s), s)))
}

fn parse_surfaces<'a>(surfaces: impl IntoIterator<Item = &'a str>) -> Vec<Raw> {
    surfaces
        .into_iter()
        .filter_map(Raw::parse)
        .map(|s| Raw { a: 1.0, ..s })
        .collect()
}

/// Contrast of `color` (composited onto `surface`) against `surface`; `None` if either is unparseable.
pub fn contrast_ratio(color: &str, surface: &str) -> Option<f64> {
    let fg = Raw::parse(color)?;
    let bg = *parse_surfaces([surface]).first()?;
    Some(ratio(composite(fg, bg), bg))
}

/// Returns `color` unchanged when it reaches `min` against every surface;
/// otherwise moves it toward `towards` (the theme's primary text) in small
/// steps until it does. Unparseable input is returned as is.
pub fn ensure_contrast(color: &str, surfaces: &[&str], towards: &str, min: f64) -> String {
    let (Some(parsed), Some(target)) = (Raw::parse(color), Raw::parse(towards)) else {
        return color.to_owned();
    };
    let backdrops = parse_surfaces(surfaces.iter().copied());
    let Some(&first) = backdrops.first() else {
        return color.to_owned();
    };
    if worst_ratio(parsed, &backdrops) >= min {
        return color.to_owned();
    }
    let base = composite(parsed, first);
    let solid_target = composite(target, first);
    for step in 1..=20 {
        let candidate = mix(base, solid_target, f64::from(step) / 20.0);
        if worst_ratio(candidate, &backdrops) >= min {
            return candidate.to_hex();
        }
    }
    solid_target.to_hex()
}

/// A quieter step below `muted` for tertiary text (timestamps, counts, hints):
/// faded toward the background as far as it can go while staying readable,
/// never fainter than `max_fade`. Equals `muted` when there is no headroom.
pub fn derive_subtle(
    muted: &str,
    surfaces: &[&str],
    background: &str,
    min: f64,
    max_fade: f64,
) -> String {
    let Some(parsed) = Raw::parse(muted) else {
        return muted.to_owned();
    };
    let backdrops = parse_surfaces(surfaces.iter().copied());
    let Some(&bg) = parse_surfaces([background]).first() else {
        return muted.to_owned();
    };
    if backdrops.is_empty() {
        return muted.to_owned();
    }
    let base = composite(parsed, bg);
    let mut best = None;
    for step in 1..=30 {
        let amount = (max_fade * f64::from(step)) / 30.0;
        let candidate = mix(base, bg, amount);
        if worst_ratio(candidate, &backdrops) < min {
            break;
        }
        best = Some(candidate);
    }
    best.map_or_else(|| muted.to_owned(), Raw::to_hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_colors_that_already_pass() {
        assert_eq!(
            ensure_contrast("#000000", &["#ffffff"], "#000000", MIN_TEXT_CONTRAST),
            "#000000"
        );
    }

    #[test]
    fn moves_failing_colors_toward_target() {
        let out = ensure_contrast("#aaaaaa", &["#ffffff"], "#000000", MIN_TEXT_CONTRAST);
        assert_ne!(out, "#aaaaaa");
        assert!(contrast_ratio(&out, "#ffffff").unwrap() >= MIN_TEXT_CONTRAST);
    }

    #[test]
    fn unparseable_input_is_returned_as_is() {
        assert_eq!(
            ensure_contrast("var(--x)", &["#fff"], "#000", MIN_TEXT_CONTRAST),
            "var(--x)"
        );
        assert_eq!(
            derive_subtle("nope", &["#fff"], "#fff", MIN_TEXT_CONTRAST, 0.3),
            "nope"
        );
    }

    #[test]
    fn subtle_stays_readable() {
        let out = derive_subtle("#000000", &["#ffffff"], "#ffffff", MIN_TEXT_CONTRAST, 0.15);
        assert_ne!(out, "#000000");
        assert!(contrast_ratio(&out, "#ffffff").unwrap() >= MIN_TEXT_CONTRAST);
    }
}
