//! ANSI escape handling and SGR segment parsing for pi extension-authored
//! text (`lib/pi/ansi.ts`).
//!
//! Pi TUI extensions style status texts, widget lines, notify messages and
//! dialog strings with ANSI SGR escapes: basic 16-colour, 256-colour or
//! 24-bit truecolor. Semantic theme colours (`ctx.ui.theme.fg(color, text)`)
//! arrive as truecolor SGR with the reserved marker tuple `r=1, g=1,
//! b=<index>` (`38;2;1;1;<index>` foreground, `48;2;1;1;<index>` background).
//!
//! A colour is an [`AnsiColor`]: an RGB triple, or a theme token a renderer
//! resolves through the app palette. [`AnsiColor::to_css`] renders the exact
//! string the React code stores, for parity checks.
//!
//! [`THEME_COLORS`] and [`THEME_BG_COLORS`] must stay in sync with
//! `extension-theme.js` on the server side.

use crate::open_request::parse_http_url;

/// `THEME_COLORS`: foreground theme names; the index is the marker `b`.
pub const THEME_COLORS: [&str; 49] = [
    "accent",
    "border",
    "borderAccent",
    "borderMuted",
    "success",
    "error",
    "warning",
    "muted",
    "dim",
    "text",
    "thinkingText",
    "scrollbarTrack",
    "scrollbarThumb",
    "searchMatchText",
    "userMessageText",
    "customMessageText",
    "customMessageLabel",
    "toolTitle",
    "toolOutput",
    "mdHeading",
    "mdLink",
    "mdLinkUrl",
    "mdCode",
    "mdCodeBlock",
    "mdCodeBlockBorder",
    "mdQuote",
    "mdQuoteBorder",
    "mdHr",
    "mdListBullet",
    "toolDiffAdded",
    "toolDiffRemoved",
    "toolDiffContext",
    "syntaxComment",
    "syntaxKeyword",
    "syntaxFunction",
    "syntaxVariable",
    "syntaxString",
    "syntaxNumber",
    "syntaxType",
    "syntaxOperator",
    "syntaxPunctuation",
    "thinkingOff",
    "thinkingMinimal",
    "thinkingLow",
    "thinkingMedium",
    "thinkingHigh",
    "thinkingXhigh",
    "thinkingMax",
    "bashMode",
];

/// `THEME_BG_COLORS`: background theme names; the index is the marker `b`.
pub const THEME_BG_COLORS: [&str; 7] = [
    "selectedBg",
    "searchMatchBg",
    "userMessageBg",
    "customMessageBg",
    "toolPendingBg",
    "toolSuccessBg",
    "toolErrorBg",
];

/// What applies when the `--term-<name>` override is not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// App tokens (CSS variable names without `--`), tried in order:
    /// `var(--a, var(--b, var(--c)))`.
    Chain(&'static [&'static str]),
    /// `var(--<status>-background, color-mix(in srgb, var(--<status>) 15%,
    /// transparent))`: the status token's own background, else 15% of it.
    Tint(&'static str),
    /// Fully transparent.
    Transparent,
}

/// A semantic colour. A renderer uses the terminal-palette override `term`
/// when its surface supplies one, otherwise the app tokens in `fallback`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeToken {
    /// Override name without the `--term-` prefix (`ansi-1`, `success`,
    /// `background`); `None` when there is no override.
    pub term: Option<&'static str>,
    pub fallback: Fallback,
}

/// A parsed colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsiColor {
    Theme(ThemeToken),
    Rgb(u8, u8, u8),
}

impl AnsiColor {
    /// The CSS string the React code stores for this colour.
    pub fn to_css(&self) -> String {
        match self {
            Self::Rgb(r, g, b) => format!("rgb({r}, {g}, {b})"),
            Self::Theme(token) => {
                let fallback = match token.fallback {
                    Fallback::Transparent => "transparent".to_owned(),
                    Fallback::Tint(status) => format!(
                        "var(--{status}-background, color-mix(in srgb, var(--{status}) 15%, transparent))"
                    ),
                    Fallback::Chain(names) => chain_css(names),
                };
                match token.term {
                    Some(term) => format!("var(--term-{term}, {fallback})"),
                    None => fallback,
                }
            }
        }
    }
}

fn chain_css(names: &[&str]) -> String {
    match names.split_first() {
        None => String::new(),
        Some((last, [])) => format!("var(--{last})"),
        Some((first, rest)) => format!("var(--{first}, {})", chain_css(rest)),
    }
}

const fn themed(term: &'static str, names: &'static [&'static str]) -> AnsiColor {
    AnsiColor::Theme(ThemeToken {
        term: Some(term),
        fallback: Fallback::Chain(names),
    })
}

const fn tinted(term: &'static str, status: &'static str) -> AnsiColor {
    AnsiColor::Theme(ThemeToken {
        term: Some(term),
        fallback: Fallback::Tint(status),
    })
}

/// `THEME_COLOR_VARS`, by marker index.
pub const THEME_COLOR_VARS: [AnsiColor; 49] = [
    themed("accent", &["primary"]),
    themed("border", &["border"]),
    themed("borderAccent", &["primary"]),
    themed("borderMuted", &["border"]),
    themed("success", &["status-success"]),
    themed("error", &["status-error"]),
    themed("warning", &["status-warning"]),
    themed("muted", &["muted-foreground"]),
    themed("dim", &["muted-foreground"]),
    themed("text", &["foreground"]),
    themed("thinkingText", &["muted-foreground"]),
    AnsiColor::Theme(ThemeToken {
        term: Some("scrollbarTrack"),
        fallback: Fallback::Transparent,
    }),
    themed(
        "scrollbarThumb",
        &["oc-scrollbar-thumb", "muted-foreground"],
    ),
    themed("searchMatchText", &["foreground"]),
    themed("userMessageText", &["foreground"]),
    themed("customMessageText", &["foreground"]),
    themed("customMessageLabel", &["muted-foreground"]),
    themed("toolTitle", &["tools-title"]),
    themed("toolOutput", &["tools-description"]),
    themed("mdHeading", &["markdown-heading1", "primary"]),
    themed("mdLink", &["markdown-link", "primary"]),
    themed("mdLinkUrl", &["muted-foreground"]),
    themed(
        "mdCode",
        &["markdown-inline-code", "syntax-string", "status-success"],
    ),
    themed("mdCodeBlock", &["syntax-foreground", "foreground"]),
    themed("mdCodeBlockBorder", &["tools-border", "border"]),
    themed("mdQuote", &["markdown-blockquote", "muted-foreground"]),
    themed("mdQuoteBorder", &["markdown-blockquote-border", "border"]),
    themed("mdHr", &["markdown-hr", "border"]),
    themed("mdListBullet", &["markdown-list-marker", "primary"]),
    themed("toolDiffAdded", &["tools-edit-added", "status-success"]),
    themed("toolDiffRemoved", &["tools-edit-removed", "status-error"]),
    themed("toolDiffContext", &["muted-foreground"]),
    themed("syntaxComment", &["syntax-comment", "muted-foreground"]),
    themed("syntaxKeyword", &["syntax-keyword", "primary"]),
    themed("syntaxFunction", &["syntax-function", "primary"]),
    themed("syntaxVariable", &["syntax-variable", "foreground"]),
    themed("syntaxString", &["syntax-string", "status-success"]),
    themed("syntaxNumber", &["syntax-number", "status-warning"]),
    themed("syntaxType", &["syntax-type", "status-info"]),
    themed("syntaxOperator", &["syntax-operator", "foreground"]),
    themed(
        "syntaxPunctuation",
        &["syntax-punctuation", "muted-foreground"],
    ),
    themed("thinkingOff", &["muted-foreground"]),
    themed("thinkingMinimal", &["muted-foreground"]),
    themed("thinkingLow", &["muted-foreground"]),
    themed("thinkingMedium", &["muted-foreground"]),
    themed("thinkingHigh", &["muted-foreground"]),
    themed("thinkingXhigh", &["muted-foreground"]),
    themed("thinkingMax", &["muted-foreground"]),
    themed("bashMode", &["primary"]),
];

/// `THEME_BG_VARS`, by marker index.
pub const THEME_BG_VARS: [AnsiColor; 7] = [
    themed("selectedBg", &["interactive-selection"]),
    themed("searchMatchBg", &["interactive-selection"]),
    themed("userMessageBg", &["surface-elevated", "card"]),
    themed("customMessageBg", &["surface-muted"]),
    tinted("toolPendingBg", "status-warning"),
    tinted("toolSuccessBg", "status-success"),
    tinted("toolErrorBg", "status-error"),
];

const ANSI_TERM: [&str; 16] = [
    "ansi-0", "ansi-1", "ansi-2", "ansi-3", "ansi-4", "ansi-5", "ansi-6", "ansi-7", "ansi-8",
    "ansi-9", "ansi-10", "ansi-11", "ansi-12", "ansi-13", "ansi-14", "ansi-15",
];

const FOREGROUND: AnsiColor = AnsiColor::Theme(ThemeToken {
    term: None,
    fallback: Fallback::Chain(&["foreground"]),
});

/// `ansiSlot`: palette slot (0-15) of an SGR colour code: 30-37/40-47 and
/// 90-97/100-107.
fn ansi_slot(code: u64) -> usize {
    (if code >= 90 {
        if code >= 100 { code - 92 } else { code - 82 }
    } else {
        code % 10
    }) as usize
}

/// `BASIC_FG_COLORS[code]` for a palette slot.
fn basic_fg_slot(slot: usize) -> AnsiColor {
    let name = match slot % 8 {
        0 => "muted-foreground",
        1 => "status-error",
        2 => "status-success",
        3 => "status-warning",
        4 | 6 => "status-info",
        5 => "primary",
        _ => "foreground",
    };
    let chain: &'static [&'static str] = match name {
        "muted-foreground" => &["muted-foreground"],
        "status-error" => &["status-error"],
        "status-success" => &["status-success"],
        "status-warning" => &["status-warning"],
        "status-info" => &["status-info"],
        "primary" => &["primary"],
        _ => &["foreground"],
    };
    themed(ANSI_TERM[slot], chain)
}

/// `BASIC_BG_COLORS[code]` for a palette slot.
fn basic_bg_slot(slot: usize) -> AnsiColor {
    let term = ANSI_TERM[slot];
    match slot % 8 {
        0 => themed(term, &["muted"]),
        1 => tinted(term, "status-error"),
        2 => tinted(term, "status-success"),
        3 => tinted(term, "status-warning"),
        4 | 6 => tinted(term, "status-info"),
        _ => themed(term, &["surface-elevated"]),
    }
}

/// `xterm256ToColor`. Codes 0-15 use the foreground table, background
/// requests included, as the TS does.
fn xterm256_to_color(code: u64) -> AnsiColor {
    if code > 255 {
        return FOREGROUND;
    }
    if code < 16 {
        return basic_fg_slot(code as usize);
    }
    if code >= 232 {
        let v = (8 + (code - 232) * 10) as u8;
        return AnsiColor::Rgb(v, v, v);
    }
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let c = (code - 16) as usize;
    AnsiColor::Rgb(STEPS[c / 36], STEPS[(c / 6) % 6], STEPS[c % 6])
}

/// `rgb(r, g, b)` from SGR numbers. CSS clamps channels to 0-255, so
/// out-of-range values are clamped here.
fn rgb(r: u64, g: u64, b: u64) -> AnsiColor {
    let clamp = |v: u64| v.min(255) as u8;
    AnsiColor::Rgb(clamp(r), clamp(g), clamp(b))
}

fn truecolor_fg(r: u64, g: u64, b: u64) -> AnsiColor {
    if r == 1 && g == 1 && b < THEME_COLOR_VARS.len() as u64 {
        return THEME_COLOR_VARS[b as usize];
    }
    rgb(r, g, b)
}

fn truecolor_bg(r: u64, g: u64, b: u64) -> AnsiColor {
    if r == 1 && g == 1 && b < THEME_BG_VARS.len() as u64 {
        return THEME_BG_VARS[b as usize];
    }
    rgb(r, g, b)
}

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Length of the escape sequence starting at `bytes[at]` (an ESC), or `None`
/// when the pattern does not match there. Port of the `ANSI_PATTERN`
/// alternatives, tried in the same order.
fn escape_len(bytes: &[u8], at: usize) -> Option<usize> {
    let second = *bytes.get(at + 1)?;
    let mut i = at + 2;

    // CSI: `[` [0-?]* [ -/]* [@-~]
    if second == b'[' {
        while bytes.get(i).is_some_and(|b| (0x30..=0x3f).contains(b)) {
            i += 1;
        }
        while bytes.get(i).is_some_and(|b| (0x20..=0x2f).contains(b)) {
            i += 1;
        }
        if bytes.get(i).is_some_and(|b| (0x40..=0x7e).contains(b)) {
            return Some(i + 1 - at);
        }
    }

    // OSC `]` and APC `_`: body without BEL/ESC, ended by BEL or ESC `\`.
    if second == b']' || second == b'_' {
        while bytes.get(i).is_some_and(|&b| b != BEL && b != ESC) {
            i += 1;
        }
        match bytes.get(i) {
            Some(&BEL) => return Some(i + 1 - at),
            Some(&ESC) if bytes.get(i + 1) == Some(&b'\\') => return Some(i + 2 - at),
            _ => {}
        }
    }

    // DCS/SOS/PM/APC: [PX^_] body without ESC, ended by ESC `\`.
    if matches!(second, b'P' | b'X' | b'^' | b'_') {
        while bytes.get(i).is_some_and(|&b| b != ESC) {
            i += 1;
        }
        if bytes.get(i) == Some(&ESC) && bytes.get(i + 1) == Some(&b'\\') {
            return Some(i + 2 - at);
        }
    }

    // Two-character escape: [@-Z\\-_]
    if (0x40..=0x5a).contains(&second) || (0x5c..=0x5f).contains(&second) {
        return Some(2);
    }
    None
}

/// `safeHyperlink`: the URL to open for an OSC 8 hyperlink, or `None` when it
/// is not an http(s) URL. Programs choose these targets, so nothing else is
/// linked. The result is the normalised `href` (spaces and other unsafe
/// characters percent-encoded, scheme and host lowercase).
pub fn safe_hyperlink(href: Option<&str>) -> Option<String> {
    let href = href.filter(|h| !h.is_empty())?;
    let parsed = parse_http_url(href)?;
    let colon = href.find(':')?;
    let scheme = href[..colon].to_ascii_lowercase();
    let rest = href[colon + 1..].trim_start_matches(['/', '\\']);
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let userinfo = rest[..end].rsplit_once('@').map(|(u, _)| u);
    let tail = &rest[end..];
    let (path_and_query, fragment) = match tail.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (tail, None),
    };
    let query = path_and_query.split_once('?').map(|(_, q)| q);
    let mut out = format!("{scheme}://");
    if let Some(userinfo) = userinfo {
        out.push_str(&encode(userinfo, b" \"<>`{}/:;=@[\\]^|"));
        out.push('@');
    }
    out.push_str(&parsed.host);
    out.push_str(&encode(&parsed.pathname, b" \"<>`{}"));
    if let Some(query) = query {
        out.push('?');
        out.push_str(&encode(query, b" \"<>'"));
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(&encode(fragment, b" \"<>`"));
    }
    Some(out)
}

/// Percent-encode controls, non-ASCII and the listed ASCII bytes.
fn encode(text: &str, unsafe_bytes: &[u8]) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b <= 0x20 || b >= 0x7f || unsafe_bytes.contains(&b) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
    out
}

/// `extractAnsiTruecolor`: a leading 24-bit foreground colour (a theme marker
/// tuple gives its theme token), or `None` when the text carries no
/// truecolor sequence. Use [`AnsiColor::to_css`] for the React string.
pub fn extract_truecolor(text: &str) -> Option<AnsiColor> {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(offset) = text[from..].find("\u{1b}[38;2;") {
        let start = from + offset + 7;
        if let Some(color) = truecolor_params(bytes, start) {
            return Some(color);
        }
        from += offset + 1;
    }
    None
}

/// `(\d+);(\d+);(\d+)m` at `start`.
fn truecolor_params(bytes: &[u8], start: usize) -> Option<AnsiColor> {
    let mut at = start;
    let mut values = [0u64; 3];
    for (n, value) in values.iter_mut().enumerate() {
        let digits = bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        *value = parse_number(&bytes[at..at + digits]);
        at += digits;
        let expected = if n < 2 { b';' } else { b'm' };
        if bytes.get(at) != Some(&expected) {
            return None;
        }
        at += 1;
    }
    Some(truecolor_fg(values[0], values[1], values[2]))
}

/// `parseInt(digits, 10)`, saturating.
fn parse_number(digits: &[u8]) -> u64 {
    digits.iter().fold(0u64, |acc, d| {
        acc.saturating_mul(10).saturating_add(u64::from(d - b'0'))
    })
}

/// `containsAnsiEscape`: fast containment check so clean text skips scanning.
pub fn contains_escape(text: &str) -> bool {
    text.contains('\u{1b}')
}

/// `AnsiSegment`: one run of text with a single style.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub fg: Option<AnsiColor>,
    pub bg: Option<AnsiColor>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub inverse: bool,
    /// Target of an OSC 8 hyperlink around this text, as the program sent it.
    pub href: Option<String>,
}

/// `StyleState`: the style the parser carries between escapes.
#[derive(Default)]
struct Style {
    fg: Option<AnsiColor>,
    bg: Option<AnsiColor>,
    href: Option<String>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    inverse: bool,
}

impl Style {
    fn reset(&mut self) {
        let href = self.href.take();
        *self = Self {
            href,
            ..Self::default()
        };
    }

    fn matches(&self, prev: &Segment) -> bool {
        prev.fg == self.fg
            && prev.bg == self.bg
            && prev.bold == self.bold
            && prev.dim == self.dim
            && prev.italic == self.italic
            && prev.underline == self.underline
            && prev.strikethrough == self.strikethrough
            && prev.inverse == self.inverse
            && prev.href == self.href
    }
}

fn push_text(segments: &mut Vec<Segment>, style: &Style, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    if let Some(prev) = segments.last_mut()
        && style.matches(prev)
    {
        prev.text.push_str(chunk);
        return;
    }
    segments.push(Segment {
        text: chunk.to_owned(),
        fg: style.fg,
        bg: style.bg,
        bold: style.bold,
        dim: style.dim,
        italic: style.italic,
        underline: style.underline,
        strikethrough: style.strikethrough,
        inverse: style.inverse,
        href: style.href.clone(),
    });
}

/// `parseAnsiSegments`: ANSI escape sequences into styled text segments.
/// Plain text with no ESC is a single segment; empty text has none.
pub fn parse_segments(text: &str) -> Vec<Segment> {
    if text.is_empty() {
        return Vec::new();
    }
    if !contains_escape(text) {
        return vec![Segment {
            text: text.to_owned(),
            ..Segment::default()
        }];
    }

    let bytes = text.as_bytes();
    let mut segments = Vec::new();
    let mut style = Style::default();
    let mut last = 0;
    let mut at = 0;

    while at < bytes.len() {
        if bytes[at] != ESC {
            at += 1;
            continue;
        }
        let Some(len) = escape_len(bytes, at) else {
            at += 1;
            continue;
        };
        if at > last {
            push_text(&mut segments, &style, &text[last..at]);
        }
        let token = &text[at..at + len];
        at += len;
        last = at;

        // OSC 8 hyperlink: ESC ] 8 ; params ; URI ST. An empty URI ends the
        // link. SGR resets leave it alone, as in a terminal.
        if let Some(body) = token.strip_prefix("\u{1b}]8;") {
            let body = body
                .strip_suffix('\u{7}')
                .or_else(|| body.strip_suffix("\u{1b}\\"))
                .unwrap_or(body);
            let uri = body.find(';').map_or(body, |i| &body[i + 1..]);
            style.href = (!uri.is_empty()).then(|| uri.to_owned());
            continue;
        }

        // Only CSI SGR (`m`) with digits and `;` changes style; other CSI
        // and escapes are stripped.
        if let Some(params) = token.strip_prefix("\u{1b}[")
            && let Some(params) = params.strip_suffix('m')
            && params.bytes().all(|b| b.is_ascii_digit() || b == b';')
        {
            apply_sgr(&mut style, params);
        }
    }

    if last < text.len() {
        push_text(&mut segments, &style, &text[last..]);
    }
    segments
}

/// The SGR loop of `parseAnsiSegments` over one parameter string.
fn apply_sgr(style: &mut Style, params: &str) {
    let codes: Vec<u64> = if params.is_empty() {
        vec![0]
    } else {
        params
            .split(';')
            .map(|s| {
                if s.is_empty() {
                    0
                } else {
                    parse_number(s.as_bytes())
                }
            })
            .collect()
    };
    let mut i = 0;
    while i < codes.len() {
        let code = codes[i];
        match code {
            0 => {
                style.reset();
                i += 1;
            }
            1 => {
                style.bold = true;
                i += 1;
            }
            2 => {
                style.dim = true;
                i += 1;
            }
            3 => {
                style.italic = true;
                i += 1;
            }
            4 => {
                style.underline = true;
                i += 1;
            }
            7 => {
                style.inverse = true;
                i += 1;
            }
            9 => {
                style.strikethrough = true;
                i += 1;
            }
            22 => {
                style.bold = false;
                style.dim = false;
                i += 1;
            }
            23 => {
                style.italic = false;
                i += 1;
            }
            24 => {
                style.underline = false;
                i += 1;
            }
            27 => {
                style.inverse = false;
                i += 1;
            }
            29 => {
                style.strikethrough = false;
                i += 1;
            }
            30..=37 | 90..=97 => {
                style.fg = Some(basic_fg_slot(ansi_slot(code)));
                i += 1;
            }
            39 => {
                style.fg = None;
                i += 1;
            }
            40..=47 | 100..=107 => {
                style.bg = Some(basic_bg_slot(ansi_slot(code)));
                i += 1;
            }
            49 => {
                style.bg = None;
                i += 1;
            }
            38 | 48 => {
                let foreground = code == 38;
                match codes.get(i + 1) {
                    Some(5) => {
                        if let Some(&index) = codes.get(i + 2) {
                            let color = Some(xterm256_to_color(index));
                            if foreground {
                                style.fg = color;
                            } else {
                                style.bg = color;
                            }
                        }
                        i += 3;
                    }
                    Some(2) => {
                        if let (Some(&r), Some(&g), Some(&b)) =
                            (codes.get(i + 2), codes.get(i + 3), codes.get(i + 4))
                        {
                            if foreground {
                                style.fg = Some(truecolor_fg(r, g, b));
                            } else {
                                style.bg = Some(truecolor_bg(r, g, b));
                            }
                        }
                        i += 5;
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
}

/// Opacity of dim text.
pub const DIM_OPACITY: f32 = 0.65;

/// The inline style `renderSegmentStyle` builds (the CSS properties as plain
/// values). A `None` field is not set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SegmentStyle {
    /// `color`.
    pub color: Option<AnsiColor>,
    /// `backgroundColor`.
    pub background: Option<AnsiColor>,
    /// `fontWeight: 600`.
    pub bold: bool,
    /// `opacity`, [`DIM_OPACITY`] for dim text.
    pub opacity: Option<f32>,
    /// `fontStyle: italic`.
    pub italic: bool,
    /// `textDecoration` includes `underline`.
    pub underline: bool,
    /// `textDecoration` includes `line-through`.
    pub line_through: bool,
}

/// `renderSegmentStyle`: the style of one parsed segment; `None` when it is
/// unstyled. Inverse swaps the colours, with the surface background and the
/// foreground as defaults.
pub fn segment_style(segment: &Segment) -> Option<SegmentStyle> {
    let mut fg = segment.fg;
    let mut bg = segment.bg;
    if segment.inverse {
        let swapped = fg;
        fg = Some(bg.unwrap_or(themed("background", &["surface-background", "background"])));
        bg = Some(swapped.unwrap_or(themed("foreground", &["foreground"])));
    }
    let style = SegmentStyle {
        color: fg,
        background: bg,
        bold: segment.bold,
        opacity: segment.dim.then_some(DIM_OPACITY),
        italic: segment.italic,
        underline: segment.underline,
        line_through: segment.strikethrough,
    };
    (style != SegmentStyle::default()).then_some(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A surface can supply a terminal palette; elsewhere the fallback applies.
    fn term(name: &str, fallback: &str) -> String {
        format!("var(--term-{name}, {fallback})")
    }

    fn css(color: Option<AnsiColor>) -> Option<String> {
        color.map(|c| c.to_css())
    }

    fn plain(text: &str) -> Segment {
        Segment {
            text: text.to_owned(),
            ..Segment::default()
        }
    }

    fn tinted_css(status: &str) -> String {
        format!("var(--{status}-background, color-mix(in srgb, var(--{status}) 15%, transparent))")
    }

    #[test]
    fn pins_the_canonical_theme_colors_and_theme_bg_colors_lists_in_exact_order() {
        assert_eq!(THEME_COLORS.len(), 49);
        assert_eq!(THEME_COLORS[0], "accent");
        assert_eq!(THEME_COLORS[4], "success");
        assert_eq!(THEME_COLORS[12], "scrollbarThumb");
        assert_eq!(THEME_COLORS[28], "mdListBullet");
        assert_eq!(THEME_COLORS[40], "syntaxPunctuation");
        assert_eq!(THEME_COLORS[48], "bashMode");
        assert_eq!(
            THEME_BG_COLORS,
            [
                "selectedBg",
                "searchMatchBg",
                "userMessageBg",
                "customMessageBg",
                "toolPendingBg",
                "toolSuccessBg",
                "toolErrorBg",
            ]
        );
        // Every index names its own override.
        for (i, name) in THEME_COLORS.iter().enumerate() {
            let AnsiColor::Theme(token) = THEME_COLOR_VARS[i] else {
                panic!("theme colour {i} is not a theme token");
            };
            assert_eq!(token.term, Some(*name));
        }
        for (i, name) in THEME_BG_COLORS.iter().enumerate() {
            let AnsiColor::Theme(token) = THEME_BG_VARS[i] else {
                panic!("theme background {i} is not a theme token");
            };
            assert_eq!(token.term, Some(*name));
        }
    }

    #[test]
    fn theme_fallbacks_render_the_css_the_react_code_stores() {
        assert_eq!(
            THEME_COLOR_VARS[12].to_css(),
            "var(--term-scrollbarThumb, var(--oc-scrollbar-thumb, var(--muted-foreground)))"
        );
        assert_eq!(
            THEME_COLOR_VARS[11].to_css(),
            "var(--term-scrollbarTrack, transparent)"
        );
        assert_eq!(
            THEME_COLOR_VARS[22].to_css(),
            "var(--term-mdCode, var(--markdown-inline-code, var(--syntax-string, var(--status-success))))"
        );
        assert_eq!(
            THEME_BG_VARS[2].to_css(),
            "var(--term-userMessageBg, var(--surface-elevated, var(--card)))"
        );
        assert_eq!(
            THEME_BG_VARS[6].to_css(),
            term("toolErrorBg", &tinted_css("status-error"))
        );
    }

    #[test]
    fn extracts_rgb_components_from_a_24_bit_sequence() {
        // balance mode pink from modes.json (#F472B6)
        assert_eq!(
            css(extract_truecolor(
                "\u{1b}[38;2;244;114;182mmode:balance/max\u{1b}[39m"
            )),
            Some("rgb(244, 114, 182)".to_owned())
        );
    }

    #[test]
    fn returns_none_for_plain_text_and_non_truecolor_sgr() {
        assert_eq!(extract_truecolor("plain status"), None);
        assert_eq!(extract_truecolor("\u{1b}[31mred\u{1b}[0m"), None);
    }

    #[test]
    fn uses_the_first_truecolor_when_several_appear() {
        assert_eq!(
            css(extract_truecolor(
                "\u{1b}[38;2;1;2;3ma\u{1b}[39m\u{1b}[38;2;9;9;9mb\u{1b}[39m"
            )),
            Some("rgb(1, 2, 3)".to_owned())
        );
    }

    #[test]
    fn extracts_theme_marker_tuples_as_theme_tokens() {
        assert_eq!(
            extract_truecolor("\u{1b}[38;2;1;1;4mx"),
            Some(THEME_COLOR_VARS[4])
        );
        assert_eq!(
            css(extract_truecolor("\u{1b}[38;2;1;1;99mx")),
            Some("rgb(1, 1, 99)".to_owned())
        );
    }

    #[test]
    fn detects_escape_characters_cheaply() {
        assert!(contains_escape("\u{1b}[39m"));
        assert!(!contains_escape("clean"));
        assert!(!contains_escape(""));
    }

    #[test]
    fn fast_path_returns_clean_text_without_allocating_extra_objects() {
        assert_eq!(
            parse_segments("simple string"),
            vec![plain("simple string")]
        );
        assert_eq!(parse_segments(""), Vec::<Segment>::new());
    }

    #[test]
    fn parses_styles_bold_dim_italic_underline_strikethrough_inverse() {
        let raw = "\u{1b}[1mbold\u{1b}[22m \u{1b}[2mdim\u{1b}[22m \u{1b}[3mitalic\u{1b}[23m \u{1b}[4munderline\u{1b}[24m \u{1b}[9mstrike\u{1b}[29m";
        let styled = |text: &str, apply: fn(&mut Segment)| {
            let mut segment = plain(text);
            apply(&mut segment);
            segment
        };
        assert_eq!(
            parse_segments(raw),
            vec![
                styled("bold", |s| s.bold = true),
                plain(" "),
                styled("dim", |s| s.dim = true),
                plain(" "),
                styled("italic", |s| s.italic = true),
                plain(" "),
                styled("underline", |s| s.underline = true),
                plain(" "),
                styled("strike", |s| s.strikethrough = true),
            ]
        );
    }

    #[test]
    fn handles_full_reset() {
        let segments = parse_segments("\u{1b}[1m\u{1b}[31mboldred\u{1b}[0mplain");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "boldred");
        assert!(segments[0].bold);
        assert_eq!(
            css(segments[0].fg),
            Some(term("ansi-1", "var(--status-error)"))
        );
        assert_eq!(segments[0].bg, None);
        assert_eq!(segments[1], plain("plain"));
    }

    #[test]
    fn maps_basic_16_foreground_and_background_colors_to_semantic_variables() {
        let raw = "\u{1b}[31merror\u{1b}[39m \u{1b}[32msuccess\u{1b}[39m \u{1b}[33mwarn\u{1b}[39m \u{1b}[34minfo\u{1b}[39m \u{1b}[41mbg-err\u{1b}[49m";
        let segments = parse_segments(raw);
        let texts: Vec<_> = segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "error", " ", "success", " ", "warn", " ", "info", " ", "bg-err"
            ]
        );
        assert_eq!(
            css(segments[0].fg),
            Some(term("ansi-1", "var(--status-error)"))
        );
        assert_eq!(
            css(segments[2].fg),
            Some(term("ansi-2", "var(--status-success)"))
        );
        assert_eq!(
            css(segments[4].fg),
            Some(term("ansi-3", "var(--status-warning)"))
        );
        assert_eq!(
            css(segments[6].fg),
            Some(term("ansi-4", "var(--status-info)"))
        );
        assert_eq!(
            css(segments[8].bg),
            Some(term("ansi-1", &tinted_css("status-error")))
        );
        assert_eq!(segments[8].fg, None);
        for gap in [1, 3, 5, 7] {
            assert_eq!(segments[gap], plain(" "));
        }
    }

    #[test]
    fn maps_bright_colors_to_the_upper_eight_terminal_slots() {
        let raw = "\u{1b}[90ma\u{1b}[97mb\u{1b}[39m\u{1b}[100mc\u{1b}[107md";
        let terms: Vec<_> = parse_segments(raw)
            .iter()
            .map(|segment| match segment.fg.or(segment.bg) {
                Some(AnsiColor::Theme(token)) => token.term.unwrap_or("").to_owned(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(terms, ["ansi-8", "ansi-15", "ansi-8", "ansi-15"]);
    }

    #[test]
    fn parses_256_colors() {
        // 16 is 0,0,0
        let segments =
            parse_segments("\u{1b}[38;5;16mcolor16\u{1b}[39m \u{1b}[48;5;196mbg196\u{1b}[49m");
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].text, "color16");
        assert_eq!(css(segments[0].fg), Some("rgb(0, 0, 0)".to_owned()));
        assert_eq!(segments[1], plain(" "));
        assert_eq!(segments[2].text, "bg196");
        assert_eq!(css(segments[2].bg), Some("rgb(255, 0, 0)".to_owned()));
        assert_eq!(segments[2].fg, None);
    }

    #[test]
    fn parses_256_color_grayscale_basic_and_out_of_range_codes() {
        let color = |raw: &str| css(parse_segments(raw)[0].fg);
        assert_eq!(color("\u{1b}[38;5;232mx"), Some("rgb(8, 8, 8)".to_owned()));
        assert_eq!(
            color("\u{1b}[38;5;255mx"),
            Some("rgb(238, 238, 238)".to_owned())
        );
        assert_eq!(
            color("\u{1b}[38;5;1mx"),
            Some(term("ansi-1", "var(--status-error)"))
        );
        assert_eq!(
            color("\u{1b}[38;5;9mx"),
            Some(term("ansi-9", "var(--status-error)"))
        );
        assert_eq!(
            color("\u{1b}[38;5;300mx"),
            Some("var(--foreground)".to_owned())
        );
    }

    #[test]
    fn parses_literal_truecolor() {
        let segments = parse_segments(
            "\u{1b}[38;2;244;114;182mpink\u{1b}[39m \u{1b}[48;2;50;60;70mbg\u{1b}[49m",
        );
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].text, "pink");
        assert_eq!(segments[0].fg, Some(AnsiColor::Rgb(244, 114, 182)));
        assert_eq!(segments[1], plain(" "));
        assert_eq!(segments[2].text, "bg");
        assert_eq!(segments[2].bg, Some(AnsiColor::Rgb(50, 60, 70)));
    }

    #[test]
    fn decodes_reserved_marker_tuples_to_pichamber_css_tokens() {
        let success_index = THEME_COLORS.iter().position(|n| *n == "success").unwrap();
        let selected_bg_index = THEME_BG_COLORS
            .iter()
            .position(|n| *n == "selectedBg")
            .unwrap();
        let raw = format!(
            "\u{1b}[38;2;1;1;{success_index}msuccessText\u{1b}[39m \u{1b}[48;2;1;1;{selected_bg_index}mselectedBg\u{1b}[49m"
        );
        let segments = parse_segments(&raw);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].text, "successText");
        assert_eq!(
            css(segments[0].fg),
            Some(term("success", "var(--status-success)"))
        );
        assert_eq!(segments[1], plain(" "));
        assert_eq!(segments[2].text, "selectedBg");
        assert_eq!(
            css(segments[2].bg),
            Some(term("selectedBg", "var(--interactive-selection)"))
        );
    }

    #[test]
    fn handles_inverse_formatting_flag() {
        let segments = parse_segments("\u{1b}[31m\u{1b}[42m\u{1b}[7minverted\u{1b}[27m");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "inverted");
        assert_eq!(
            css(segments[0].fg),
            Some(term("ansi-1", "var(--status-error)"))
        );
        assert_eq!(
            css(segments[0].bg),
            Some(term("ansi-2", &tinted_css("status-success")))
        );
        assert!(segments[0].inverse);
    }

    #[test]
    fn strips_non_sgr_csi_commands_and_ignores_malformed_sequences_gracefully() {
        let raw = "\u{1b}[2Kcleaned\u{1b}[1G \u{1b}[38;2;999;999;999mtext\u{1b}[999m done";
        let joined: String = parse_segments(raw)
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(joined, "cleaned text done");
    }

    #[test]
    fn strips_private_mode_csi_sequences_without_leaking_sequence_parameter_text() {
        let raw = "Cursor \u{1b}[?25hshown, bracketed paste \u{1b}[?2004lenabled\u{1b}[?25l";
        assert_eq!(
            parse_segments(raw),
            vec![plain("Cursor shown, bracketed paste enabled")]
        );

        // Private mode mixed with styled text
        let mixed = "\u{1b}[?25h\u{1b}[32mSuccess\u{1b}[39m\u{1b}[?2004l \u{1b}[38;2;1;1;4mThemeToken\u{1b}[39m";
        let segments = parse_segments(mixed);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].text, "Success");
        assert_eq!(
            css(segments[0].fg),
            Some(term("ansi-2", "var(--status-success)"))
        );
        assert_eq!(segments[1], plain(" "));
        assert_eq!(segments[2].text, "ThemeToken");
        assert_eq!(
            css(segments[2].fg),
            Some(term("success", "var(--status-success)"))
        );
    }

    #[test]
    fn skips_osc_apc_and_two_character_escapes() {
        assert_eq!(
            parse_segments("a\u{1b}]0;title\u{7}b\u{1b}_app\u{1b}\\c\u{1b}Md"),
            vec![plain("abcd")]
        );
        // An unterminated OSC loses only its two introducer bytes.
        assert_eq!(parse_segments("a\u{1b}]0;titleb"), vec![plain("a0;titleb")]);
        // An ESC [ that is not a complete CSI stays in the text.
        assert_eq!(
            parse_segments("a\u{1b}[\u{1}b"),
            vec![plain("a\u{1b}[\u{1}b")]
        );
    }

    #[test]
    fn carries_the_link_target_on_the_text_with_either_terminator() {
        let st = "\u{1b}]8;;https://auth.example/authorize?x=1\u{1b}\\open\u{1b}]8;;\u{1b}\\ after";
        let segments = parse_segments(st);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "open");
        assert_eq!(
            segments[0].href.as_deref(),
            Some("https://auth.example/authorize?x=1")
        );
        assert_eq!(segments[1], plain(" after"));

        let bel = "\u{1b}]8;id=a;https://x.example/\u{7}link\u{1b}]8;;\u{7}";
        let segments = parse_segments(bel);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "link");
        assert_eq!(segments[0].href.as_deref(), Some("https://x.example/"));
    }

    #[test]
    fn links_survive_sgr_resets_inside_the_link() {
        let text = "\u{1b}]8;;https://x.example/\u{7}\u{1b}[36mab\u{1b}[0mcd\u{1b}]8;;\u{7}";
        let segments = parse_segments(text);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "ab");
        assert_eq!(
            css(segments[0].fg),
            Some(term("ansi-6", "var(--status-info)"))
        );
        assert_eq!(segments[0].href.as_deref(), Some("https://x.example/"));
        assert_eq!(segments[1].text, "cd");
        assert_eq!(segments[1].fg, None);
        assert_eq!(segments[1].href.as_deref(), Some("https://x.example/"));
    }

    #[test]
    fn only_http_and_https_targets_are_linkable() {
        assert_eq!(
            safe_hyperlink(Some("https://x.example/a b")).as_deref(),
            Some("https://x.example/a%20b")
        );
        assert_eq!(
            safe_hyperlink(Some("http://127.0.0.1:3000/")).as_deref(),
            Some("http://127.0.0.1:3000/")
        );
        assert_eq!(safe_hyperlink(Some("javascript:alert(1)")), None);
        assert_eq!(safe_hyperlink(Some("file:///etc/passwd")), None);
        assert_eq!(safe_hyperlink(Some("not a url")), None);
        assert_eq!(safe_hyperlink(None), None);
    }

    #[test]
    fn segment_style_is_none_for_unstyled_text() {
        assert_eq!(segment_style(&plain("x")), None);
    }

    #[test]
    fn segment_style_carries_weight_opacity_style_and_decoration() {
        let segment = Segment {
            bold: true,
            dim: true,
            italic: true,
            underline: true,
            strikethrough: true,
            ..plain("x")
        };
        let style = segment_style(&segment).unwrap();
        assert!(style.bold && style.italic && style.underline && style.line_through);
        assert_eq!(style.opacity, Some(0.65));
        assert_eq!(style.color, None);
        assert_eq!(style.background, None);
    }

    #[test]
    fn segment_style_inverse_swaps_colors_and_fills_defaults() {
        let segment = Segment {
            inverse: true,
            ..plain("x")
        };
        let style = segment_style(&segment).unwrap();
        assert_eq!(
            css(style.color),
            Some(term(
                "background",
                "var(--surface-background, var(--background))"
            ))
        );
        assert_eq!(
            css(style.background),
            Some(term("foreground", "var(--foreground)"))
        );

        let segments = parse_segments("\u{1b}[31m\u{1b}[42m\u{1b}[7mx");
        let style = segment_style(&segments[0]).unwrap();
        assert_eq!(style.color, segments[0].bg);
        assert_eq!(style.background, segments[0].fg);
    }
}
