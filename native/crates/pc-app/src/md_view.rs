//! Markdown blocks to GPUI elements, styled like `.markdown-content` in the web UI (index.css,
//! design-system.css) and measured against the React layout dump of the `markdown` fixture:
//! 14 px / 23 px body, headings 1.125/1.0625/1 em at 600, `–` bullets in a 2 em gutter, 13 px
//! mono inline code on the inline-code tint, code cards with a language header and line numbers,
//! tables in a rounded bordered frame. Vertical spacing reproduces CSS margin collapsing.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled,
    div, font, px,
};
use pc_markdown::highlight::{self, Token};
use pc_markdown::{Align, Block, Inline, ListItem};
use pc_ui::{Icon, IconButton, Ink, Palette, RichRun, RichText};

/// `round(1.625em)` at 14 px.
pub const LINE_HEIGHT: f32 = 23.0;
const BODY: f32 = 14.0;
const CODE: f32 = 13.0;
/// `--markdown-paragraph-spacing`.
const PARAGRAPH_GAP: f32 = 12.0;
/// `--markdown-divider-spacing` (0.85rem).
const DIVIDER_GAP: f32 = 13.6;

pub struct MdCtx<'a> {
    pub p: &'a Palette,
    pub sans: SharedString,
    pub mono: SharedString,
    /// Highlight code blocks (only once the message settled).
    pub highlight: bool,
    /// Source byte ranges (of the parsed source) painted with reduced opacity.
    pub ink: &'a [(Range<usize>, f32)],
    /// Reasoning style: everything in `surface-muted-foreground`, no emphasis colours.
    pub muted: bool,
    /// Prose line height: 23 (`leading-relaxed`) in message bodies, 21 in the activity rail.
    pub line_height: f32,
    /// Where Markdown images load (none: images show their alt text).
    pub images: Option<&'a crate::md_images::MdImages>,
    /// Text selection: the list item, and the next position within it.
    pub select: Option<(u32, &'a std::cell::Cell<u32>)>,
}

impl MdCtx<'_> {
    fn color(&self, name: &str, fallback: &str) -> Hsla {
        if self.muted {
            return self.p.c("surface-muted-foreground");
        }
        self.p.try_c(name).unwrap_or_else(|| self.p.c(fallback))
    }
}

/// A block with its CSS vertical margins, so siblings can collapse them.
struct Spaced {
    el: AnyElement,
    top: f32,
    bottom: f32,
}

/// Render blocks as a column. The last block's bottom margin is dropped (`p:last-child` `mb-0`,
/// and a padded parent ends the flow). The first block keeps its top margin in assistant text,
/// whose wrapper has padding, so it doesn't collapse; `trim_top` drops it as the user bubble's
/// `[&_.markdown-content>*:first-child]:mt-0` does.
pub fn render(blocks: &[Block], cx_md: &MdCtx, trim_top: bool, cx: &App) -> AnyElement {
    let items: Vec<Spaced> = blocks.iter().map(|b| block(b, cx_md, cx)).collect();
    let first_top = if trim_top {
        0.0
    } else {
        items.first().map_or(0.0, |i| i.top)
    };
    div()
        .pt(px(first_top))
        .child(column(items))
        .into_any_element()
}

/// One top-level block for a virtual-list item: its element and top margin. The caller
/// collapses margins between items with [`bottom_margin`] of the previous block.
pub fn render_block(b: &Block, m: &MdCtx, cx: &App) -> (AnyElement, f32) {
    let s = block(b, m, cx);
    (s.el, s.top)
}

/// The bottom margin `block` gives a top-level block, without building it.
pub fn bottom_margin(b: &Block) -> f32 {
    match b {
        Block::Paragraph(_) | Block::Html(_) => PARAGRAPH_GAP,
        Block::Heading { level, .. } => {
            let (scale, _, mb, _) = heading_metrics(*level);
            mb * BODY * scale
        }
        Block::List { .. } | Block::BlockQuote(_) => 0.0,
        Block::Code { .. } | Block::Table { .. } => 16.0,
        Block::Rule => DIVIDER_GAP,
    }
}

/// `(scale, margin-top em, margin-bottom em, colour token)` of a heading level.
fn heading_metrics(level: u8) -> (f32, f32, f32, &'static str) {
    match level {
        1 => (1.125, 1.0, 0.5, "markdown-heading1"),
        2 => (1.0625, 0.875, 0.375, "markdown-heading2"),
        3 => (1.0, 0.75, 0.25, "markdown-heading3"),
        _ => (1.0, 0.625, 0.25, "markdown-heading4"),
    }
}

/// Siblings with collapsed margins; the first child's top margin is the caller's business.
fn column(items: Vec<Spaced>) -> impl IntoElement {
    let mut col = div().flex().flex_col().w_full().min_w_0();
    let mut prev_bottom: Option<f32> = None;
    for item in items {
        let gap = prev_bottom.map_or(0.0, |b| b.max(item.top));
        col = col.child(div().w_full().min_w_0().mt(px(gap)).child(item.el));
        prev_bottom = Some(item.bottom);
    }
    col
}

fn block(b: &Block, m: &MdCtx, cx: &App) -> Spaced {
    match b {
        Block::Paragraph(inl) => Spaced {
            el: inline_text(
                inl,
                BODY,
                FontWeight::NORMAL,
                m.color("foreground", "foreground"),
                m,
            ),
            top: 0.0,
            bottom: PARAGRAPH_GAP,
        },
        Block::Heading { level, content } => {
            let (scale, mt, mb, token) = heading_metrics(*level);
            let size = BODY * scale;
            let fallback = if *level <= 3 { "primary" } else { "foreground" };
            Spaced {
                el: inline_text(
                    content,
                    size,
                    FontWeight::SEMIBOLD,
                    m.color(token, fallback),
                    m,
                ),
                top: mt * size,
                bottom: mb * size,
            }
        }
        Block::List { start, items } => Spaced {
            el: list(*start, items, m, cx),
            top: 0.0,
            bottom: 0.0,
        },
        Block::BlockQuote(inner) => {
            let quote = m;
            let color = m.color("markdown-blockquote", "muted-foreground");
            let items: Vec<Spaced> = inner
                .iter()
                .map(|b| match b {
                    Block::Paragraph(inl) => Spaced {
                        el: inline_text(inl, BODY, FontWeight::NORMAL, color, quote),
                        top: 0.0,
                        bottom: PARAGRAPH_GAP,
                    },
                    other => block(other, quote, cx),
                })
                .collect();
            Spaced {
                el: column(items).into_any_element(),
                top: 0.0,
                bottom: 0.0,
            }
        }
        Block::Code { lang, text } => Spaced {
            el: code_block(lang.as_deref(), text, m),
            top: 16.0,
            bottom: 16.0,
        },
        Block::Rule => Spaced {
            el: div()
                .w_full()
                .h(px(1.))
                .bg(m.color("markdown-hr", "border"))
                .into_any_element(),
            top: DIVIDER_GAP,
            bottom: DIVIDER_GAP,
        },
        Block::Table { aligns, head, rows } => Spaced {
            el: table(aligns, head, rows, m, cx),
            top: 16.0,
            bottom: 16.0,
        },
        Block::Html(html) => {
            let inl = [Inline {
                text: html.trim_end().to_string(),
                style: Default::default(),
                src: 0..0,
            }];
            Spaced {
                el: inline_text(
                    &inl,
                    BODY,
                    FontWeight::NORMAL,
                    m.color("foreground", "foreground"),
                    m,
                ),
                top: 0.0,
                bottom: PARAGRAPH_GAP,
            }
        }
    }
}

/// Inline runs as one `RichText`.
fn inline_text(
    inl: &[Inline],
    size: f32,
    weight: FontWeight,
    color: Hsla,
    m: &MdCtx,
) -> AnyElement {
    if inl.iter().any(|i| i.style.image.is_some()) {
        return with_images(inl, size, weight, color, m);
    }
    let (text, runs, ink) = runs_for(inl, size, weight, color, m);
    let rich = RichText::new(text, runs, m.line_height).ink(ink);
    match m.select {
        Some((item, next)) => {
            let sub = next.get();
            next.set(sub + 1);
            rich.selectable((item, sub)).into_any_element()
        }
        None => rich.into_any_element(),
    }
}

/// Inline runs around images. Tailwind's preflight makes `<img>` a block (`max-w-full`,
/// natural size), so the text before and after each image is its own block.
fn with_images(
    inl: &[Inline],
    size: f32,
    weight: FontWeight,
    color: Hsla,
    m: &MdCtx,
) -> AnyElement {
    let mut col = div().flex().flex_col().w_full().min_w_0();
    let mut text: Vec<Inline> = Vec::new();
    let flush = |text: &mut Vec<Inline>, col: gpui_kit::Div| {
        let mut runs = std::mem::take(text);
        if runs.iter().all(|i| i.text.trim().is_empty()) {
            return col;
        }
        // Whitespace next to a block collapses, as in a browser.
        if let Some(first) = runs.first_mut() {
            let cut = first.text.len() - first.text.trim_start().len();
            first.text.drain(..cut);
            first.src.start = (first.src.start + cut).min(first.src.end);
        }
        if let Some(last) = runs.last_mut() {
            let keep = last.text.trim_end().len();
            last.src.end = last
                .src
                .end
                .saturating_sub(last.text.len() - keep)
                .max(last.src.start);
            last.text.truncate(keep);
        }
        col.child(inline_text(&runs, size, weight, color, m))
    };
    for i in inl {
        match &i.style.image {
            Some(url) => {
                col = flush(&mut text, col);
                col = col.child(md_image(url, i, size, weight, color, m));
            }
            None => text.push(i.clone()),
        }
    }
    flush(&mut text, col).into_any_element()
}

/// One image: drawn once loaded; if it can't be, its alt text as text (the browser adds
/// its broken-image glyph).
fn md_image(
    url: &str,
    alt: &Inline,
    size: f32,
    weight: FontWeight,
    color: Hsla,
    m: &MdCtx,
) -> AnyElement {
    use crate::md_images::Lookup;
    match m.images.map(|c| c.get(url)) {
        Some(Lookup::Ready(image)) => gpui_kit::img(image)
            .max_w_full()
            .flex_none()
            .into_any_element(),
        Some(Lookup::Failed) | None if !alt.text.trim().is_empty() => {
            let mut text = alt.clone();
            text.style.image = None;
            inline_text(&[text], size, weight, color, m)
        }
        _ => div().into_any_element(),
    }
}

fn runs_for(
    inl: &[Inline],
    size: f32,
    weight: FontWeight,
    color: Hsla,
    m: &MdCtx,
) -> (String, Vec<RichRun>, Ink) {
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut ink = Vec::new();
    for i in inl {
        let s = &i.style;
        let mut f = font(if s.code {
            m.mono.clone()
        } else {
            m.sans.clone()
        });
        f.weight = if s.strong && !m.muted {
            FontWeight::BOLD
        } else {
            weight
        };
        if s.em && !m.muted {
            f.style = FontStyle::Italic;
        }
        let run_color = if s.code {
            m.color("markdown-inline-code", "foreground")
        } else if s.link.is_some() {
            m.color("markdown-link", "primary")
        } else if s.strong {
            m.color("markdown-bold", "foreground")
        } else if s.em {
            m.color("markdown-italic", "foreground")
        } else if s.del {
            m.color("markdown-strikethrough", "muted-foreground")
        } else {
            color
        };
        let base = text.len();
        // Fade ranges are in source coordinates; map them onto this run's rendered bytes.
        for (r, a) in m.ink {
            let s0 = i.rendered_offset(r.start);
            let e0 = i.rendered_offset(r.end);
            if e0 > s0 {
                ink.push((base + s0..base + e0, *a));
            }
        }
        text.push_str(&i.text);
        runs.push(RichRun {
            len: i.text.len(),
            font: f,
            size: if s.code { CODE } else { size },
            color: run_color,
            background: (s.code && !m.muted)
                .then(|| m.color("markdown-inline-code-bg", "surface-muted")),
            underline: false,
            strikethrough: s.del,
        });
    }
    (text, runs, ink)
}

/// `ul`/`ol` with `padding-left: 2em`; bullets are `–` at `-1.25em`, numbers sit outside.
fn list(start: Option<u64>, items: &[ListItem], m: &MdCtx, cx: &App) -> AnyElement {
    let color = m.color("foreground", "foreground");
    let mut col = div().flex().flex_col().w_full();
    for (n, item) in items.iter().enumerate() {
        let marker = match start {
            Some(s) => format!("{}.", s + n as u64),
            None => "–".to_string(),
        };
        let marker_el = div()
            .absolute()
            .top_0()
            .h(px(m.line_height))
            .text_size(px(BODY))
            .line_height(px(m.line_height))
            .font_family(m.sans.clone())
            .text_color(color)
            .child(marker);
        let marker_el = if start.is_some() {
            // `list-style-position: outside`: Chrome's marker is "1. " (with a space) and ends at
            // the content edge, so the number ends one space width (4.5 px at 14 px) before it.
            marker_el.left_0().w(px(28.0 - 4.5)).flex().justify_end()
        } else {
            marker_el.left(px(28.0 - 17.5))
        };
        let mut body: Vec<Spaced> = item.blocks.iter().map(|b| block(b, m, cx)).collect();
        if let Some(task) = item.task {
            body.insert(
                0,
                Spaced {
                    el: Icon::new(if task { "checkbox" } else { "checkbox-blank" })
                        .size(14.)
                        .color(m.color("muted-foreground", "muted-foreground"))
                        .into_any_element(),
                    top: 0.0,
                    bottom: 0.0,
                },
            );
        }
        // Tight items have no paragraph spacing.
        if let Some(last) = body.last_mut() {
            last.bottom = 0.0;
        }
        col = col.child(
            div()
                .relative()
                .w_full()
                .pl(px(28.))
                .child(marker_el)
                .child(column(body)),
        );
    }
    col.into_any_element()
}

fn token_color(t: Token, m: &MdCtx) -> Hsla {
    let name = match t {
        Token::Foreground => "syntax-foreground",
        Token::Comment => "syntax-comment",
        Token::String => "syntax-string",
        Token::Number => "syntax-number",
        Token::Keyword => "syntax-keyword",
        Token::Operator => "syntax-operator",
        Token::Function => "syntax-function",
        Token::Type => "syntax-type",
        Token::Variable => "syntax-variable",
        Token::Property => "syntax-variable-property",
        Token::Inserted => "status-success",
        Token::Deleted => "status-error",
    };
    m.p.try_c(name)
        .or_else(|| m.p.try_c("syntax-variable"))
        .unwrap_or_else(|| m.p.c("foreground"))
}

/// Code card: `rounded-2xl border border-border/80 bg-surface-elevated`, a 36 px header with the
/// language and a Copy button, then numbered lines (`2rem` gutter, `0.75rem` gap).
fn code_block(lang: Option<&str>, code: &str, m: &MdCtx) -> AnyElement {
    let p = m.p;
    let body = code.strip_suffix('\n').unwrap_or(code);
    let spans = if m.highlight {
        highlight::highlight_async(code, lang)
    } else {
        None
    };
    let mono = m.mono.clone();
    let plain = p.c("foreground");
    let mut lines = div().flex().flex_col().w_full();
    for (i, line) in body.split('\n').enumerate() {
        let mut runs = Vec::new();
        match spans.as_ref().and_then(|s| s.get(i)) {
            Some(spans) if !line.is_empty() => {
                let mut at = 0;
                for s in spans {
                    if s.range.start > at {
                        runs.push(code_run(s.range.start - at, &mono, plain, false, false));
                    }
                    runs.push(code_run(
                        s.range.len(),
                        &mono,
                        token_color(s.token, m),
                        s.style.bold,
                        s.style.italic,
                    ));
                    at = s.range.end;
                }
                if at < line.len() {
                    runs.push(code_run(line.len() - at, &mono, plain, false, false));
                }
            }
            _ => runs.push(code_run(line.len(), &mono, plain, false, false)),
        }
        let number = div()
            .w(px(32.))
            .flex_none()
            .pr_3()
            .border_r_1()
            .border_color(p.c("border"))
            .flex()
            .justify_end()
            .text_size(px(CODE))
            .line_height(px(LINE_HEIGHT))
            .font_family(mono.clone())
            .text_color(p.c("muted-foreground").opacity(0.45))
            .child((i + 1).to_string());
        lines = lines.child(
            div().flex().w_full().gap_3().child(number).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(RichText::new(line.to_string(), runs, LINE_HEIGHT)),
            ),
        );
    }
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(36.))
        .px_3()
        .border_b_1()
        .border_color(p.c("border/70"))
        .child(
            div()
                .text_size(px(CODE))
                .line_height(px(LINE_HEIGHT))
                .font_family(mono.clone())
                .text_color(p.c("muted-foreground"))
                .child(lang.unwrap_or("").to_string()),
        )
        .child(
            IconButton::new(
                SharedString::from(format!("copy-code-{:x}", hash(code))),
                "file-copy",
            )
            .size(22.)
            .icon_size(14.)
            .radius(4.),
        );
    div()
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(16.))
        .border_1()
        .border_color(p.c("border/80"))
        .bg(p.c("surface-elevated"))
        .child(header)
        .child(div().px_3().py(px(10.)).child(lines))
        .into_any_element()
}

fn code_run(len: usize, mono: &SharedString, color: Hsla, bold: bool, italic: bool) -> RichRun {
    let mut f = font(mono.clone());
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f.style = FontStyle::Italic;
    }
    RichRun {
        len,
        font: f,
        size: CODE,
        color,
        background: None,
        underline: false,
        strikethrough: false,
    }
}

/// Unwrapped width of a cell's inline runs, from glyph advances.
fn cell_width(cell: &[Inline], header: bool, m: &MdCtx, cx: &App) -> f32 {
    let ts = cx.text_system();
    let mut w = 0.0;
    for i in cell {
        let mut f = font(if i.style.code {
            m.mono.clone()
        } else {
            m.sans.clone()
        });
        f.weight = if i.style.strong || header {
            if header && !i.style.strong {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::BOLD
            }
        } else {
            FontWeight::NORMAL
        };
        let size = px(if i.style.code { CODE } else { BODY });
        let id = ts.resolve_font(&f);
        w += i
            .text
            .chars()
            .map(|ch| ts.advance(id, size, ch).map_or(0.0, |a| f32::from(a.width)))
            .sum::<f32>();
    }
    w
}

fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Table: a hidden toolbar row (Copy shows on hover), then `rounded-lg border border-border/80
/// bg-surface-elevated` with `px-4 py-2.5` cells, `border-border/60` rules, 600 header text.
/// Column widths follow the browser's auto layout: content width plus a share of the spare width
/// proportional to it.
fn table(
    aligns: &[Align],
    head: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    m: &MdCtx,
    cx: &App,
) -> AnyElement {
    let p = m.p;
    let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
    // Auto table layout with spare width: each column gets its max-content width (glyph
    // advances plus `px-4` and the rule) and a share of the rest proportional to it, which is
    // flex-basis and flex-grow both set to that width.
    let mut weight = vec![1.0f32; cols];
    for (ri, row) in std::iter::once(head)
        .chain(rows.iter().map(Vec::as_slice))
        .enumerate()
    {
        for (c, cell) in row.iter().enumerate() {
            let w = cell_width(cell, ri == 0, m, cx) + 33.0;
            weight[c] = weight[c].max(w);
        }
    }
    let rule = p.c("border/60");
    let cell = |c: usize, inl: &[Inline], header: bool, last_col: bool| {
        let (text, runs, _) = runs_for(
            inl,
            BODY,
            if header {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            },
            p.c("foreground"),
            m,
        );
        let mut d = div()
            .flex_grow(weight[c])
            .flex_shrink(1.)
            .flex_basis(px(weight[c]))
            .min_w_0()
            .px_4()
            .py(px(10.))
            .flex()
            .items_center()
            .child(RichText::new(text, runs, 20.0));
        if !last_col {
            d = d.border_r_1().border_color(rule);
        }
        match aligns.get(c) {
            Some(Align::Center) => d.justify_center(),
            Some(Align::Right) => d.justify_end(),
            _ => d,
        }
    };
    let mut grid = div().flex().flex_col().w_full();
    let mut head_row = div().flex().w_full().border_b_1().border_color(rule);
    for c in 0..cols {
        let inl = head.get(c).map(Vec::as_slice).unwrap_or(&[]);
        head_row = head_row.child(cell(c, inl, true, c + 1 == cols));
    }
    grid = grid.child(head_row);
    for (ri, row) in rows.iter().enumerate() {
        let mut r = div().flex().w_full();
        if ri + 1 < rows.len() {
            r = r.border_b_1().border_color(rule);
        }
        for c in 0..cols {
            let inl = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
            r = r.child(cell(c, inl, false, c + 1 == cols));
        }
        grid = grid.child(r);
    }
    let group = format!("md-table-{:x}", hash(&format!("{rows:?}")));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .child(
            // `flex items-center justify-end gap-1`, always visible.
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .h(px(25.))
                .child(
                    IconButton::new(SharedString::from(format!("{group}-copy")), "file-copy")
                        .size(22.)
                        .icon_size(14.)
                        .radius(4.),
                )
                .child(
                    IconButton::new(SharedString::from(format!("{group}-download")), "download")
                        .size(22.)
                        .icon_size(14.)
                        .radius(4.),
                ),
        )
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .rounded(px(9.))
                .border_1()
                .border_color(p.c("border/80"))
                .bg(p.c("surface-elevated"))
                .child(grid),
        )
        .into_any_element()
}
