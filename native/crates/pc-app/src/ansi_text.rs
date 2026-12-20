//! `AnsiText`: text with ANSI SGR colours and styles, and (optionally) OSC 8 http(s) links.
//!
//! The segments come from `pc_ext::ansi`; each styled segment becomes a highlight range of one
//! `StyledText`, so the text wraps and measures like plain text. Text without escapes is drawn as
//! is. A colour resolves through the app palette: there is no terminal palette on these
//! surfaces, so a `--term-*` override never applies and the fallback chain does.

use gpui_kit::{
    AnyElement, App, ElementId, FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveText,
    IntoElement, SharedString, StrikethroughStyle, StyledText, UnderlineStyle, Window, px,
};
use pc_ext::ansi::{AnsiColor, Fallback, Segment, SegmentStyle};
use pc_ui::Palette;

/// `text` with its ANSI styling. `links`: OSC 8 http(s) hyperlinks open in the browser
/// (`<AnsiText links />`); `id` names the element that takes their clicks.
pub fn ansi_text(id: impl Into<ElementId>, text: &str, links: bool, p: &Palette) -> AnyElement {
    if !pc_ext::ansi::contains_escape(text) {
        return SharedString::from(text.to_string()).into_any_element();
    }
    let segments = pc_ext::ansi::parse_segments(text);
    let (plain, highlights, hrefs) = layout(&segments, links, p);
    let styled = StyledText::new(plain).with_highlights(highlights);
    if hrefs.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = hrefs.into_iter().unzip();
    InteractiveText::new(id, styled)
        .on_click(ranges, move |ix, _: &mut Window, cx: &mut App| {
            if let Some(url) = urls.get(ix) {
                cx.open_url(url);
            }
        })
        .into_any_element()
}

type Highlights = Vec<(std::ops::Range<usize>, HighlightStyle)>;
type Links = Vec<(std::ops::Range<usize>, String)>;

/// The joined text, the highlight ranges and the link ranges (byte offsets).
fn layout(segments: &[Segment], links: bool, p: &Palette) -> (String, Highlights, Links) {
    let mut plain = String::new();
    let mut highlights = Vec::new();
    let mut hrefs = Vec::new();
    for segment in segments {
        let start = plain.len();
        plain.push_str(&segment.text);
        let range = start..plain.len();
        if range.is_empty() {
            continue;
        }
        let href = links
            .then(|| pc_ext::ansi::safe_hyperlink(segment.href.as_deref()))
            .flatten();
        let mut style = pc_ext::ansi::segment_style(segment)
            .map(|s| highlight(&s, p))
            .unwrap_or_default();
        if let Some(href) = href {
            // `underline decoration-dotted underline-offset-2`.
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            });
            hrefs.push((range.clone(), href));
        }
        if style != HighlightStyle::default() {
            highlights.push((range, style));
        }
    }
    (plain, highlights, hrefs)
}

/// `renderSegmentStyle` as a GPUI highlight.
fn highlight(s: &SegmentStyle, p: &Palette) -> HighlightStyle {
    HighlightStyle {
        color: s.color.map(|c| resolve(c, p)),
        background_color: s.background.map(|c| resolve(c, p)),
        font_weight: s.bold.then_some(FontWeight::SEMIBOLD),
        font_style: s.italic.then_some(FontStyle::Italic),
        underline: s.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        strikethrough: s.line_through.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        }),
        // CSS `opacity` as a fade of the text colour.
        fade_out: s.opacity.map(|o| 1. - o),
    }
}

/// A parsed colour in this palette.
pub fn resolve(color: AnsiColor, p: &Palette) -> Hsla {
    match color {
        AnsiColor::Rgb(r, g, b) => gpui_kit::Rgba {
            r: f32::from(r) / 255.,
            g: f32::from(g) / 255.,
            b: f32::from(b) / 255.,
            a: 1.,
        }
        .into(),
        AnsiColor::Theme(token) => match token.fallback {
            Fallback::Transparent => gpui_kit::transparent_black(),
            Fallback::Tint(status) => p
                .try_c(&format!("{status}-background"))
                .unwrap_or_else(|| p.c(status).opacity(0.15)),
            Fallback::Chain(names) => names
                .iter()
                .find_map(|n| p.try_c(n))
                .unwrap_or_else(|| p.c("foreground")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        Palette::new(pc_theme::default_theme(pc_theme::Variant::Dark))
    }

    #[test]
    fn segments_become_highlight_ranges_over_the_joined_text() {
        let p = palette();
        let segments = pc_ext::ansi::parse_segments("a \u{1b}[31mred\u{1b}[0m b");
        let (plain, highlights, links) = layout(&segments, true, &p);
        assert_eq!(plain, "a red b");
        assert_eq!(highlights.len(), 1);
        assert_eq!(highlights[0].0, 2..5);
        assert!(highlights[0].1.color.is_some());
        assert!(links.is_empty());
    }

    #[test]
    fn only_http_links_are_clickable_and_only_when_asked() {
        let p = palette();
        let text = "\u{1b}]8;;https://example.com/x\u{7}site\u{1b}]8;;\u{7} \
                    \u{1b}]8;;file:///etc/passwd\u{7}file\u{1b}]8;;\u{7}";
        let segments = pc_ext::ansi::parse_segments(text);
        let (plain, _, links) = layout(&segments, true, &p);
        assert_eq!(plain, "site file");
        assert_eq!(links, vec![(0..4, "https://example.com/x".to_string())]);
        let (_, highlights, links) = layout(&segments, false, &p);
        assert!(links.is_empty() && highlights.is_empty());
    }
}
