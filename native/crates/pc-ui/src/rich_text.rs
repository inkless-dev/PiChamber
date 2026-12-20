//! `RichText`: wrapped text whose runs may differ in font *size* (GPUI's `StyledText` runs can't),
//! as the web UI mixes 14 px prose with 13 px inline code. It also carries the streaming reveal:
//! only bytes before `shown` are laid out, and `ink` ranges paint with reduced opacity (word fade).
//!
//! Wrapping follows the browser closely enough for parity: break opportunities after spaces and
//! after a hyphen between letters; a word wider than the line breaks between characters; `\n`
//! breaks (pre-wrap or hard breaks). Each fragment is shaped with its own font and size through
//! GPUI's line-layout cache, so repeated frames reuse shaping.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    App, AvailableSpace, Bounds, Element, ElementId, Font, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Pixels, SharedString, Style, TextAlign, TextRun, Window, fill,
    point, px, size,
};

/// Byte ranges and the opacity they paint with (the streaming word fade).
pub type Ink = Vec<(Range<usize>, f32)>;

#[derive(Clone, Debug, PartialEq)]
pub struct RichRun {
    pub len: usize,
    pub font: Font,
    pub size: f32,
    pub color: Hsla,
    /// Inline background (inline code), drawn around the glyphs' content box.
    pub background: Option<Hsla>,
    pub underline: bool,
    pub strikethrough: bool,
}

/// A laid-out fragment: one run's bytes on one line.
#[derive(Clone, Debug)]
struct Frag {
    run: usize,
    range: Range<usize>,
    x: f32,
    width: f32,
}

#[derive(Clone, Debug, Default)]
struct Line {
    frags: Vec<Frag>,
}

#[derive(Default)]
struct Measured {
    lines: Vec<Line>,
}

/// Wrapped text with mixed font sizes, plus reveal (`shown`) and per-range opacity (`ink`).
pub struct RichText {
    text: SharedString,
    runs: Rc<Vec<RichRun>>,
    line_height: f32,
    shown: Option<usize>,
    max_lines: Option<usize>,
    ink: Ink,
    measured: Rc<RefCell<Measured>>,
    /// Takes part in text selection under this key.
    select: Option<crate::selection::PieceKey>,
}

impl RichText {
    pub fn new(text: impl Into<SharedString>, runs: Vec<RichRun>, line_height: f32) -> Self {
        Self {
            text: text.into(),
            runs: Rc::new(runs),
            line_height,
            shown: None,
            max_lines: None,
            ink: Vec::new(),
            measured: Rc::default(),
            select: None,
        }
    }

    /// Selectable as part of the window's [`Selections`](crate::selection::Selections),
    /// in document order by `key`.
    pub fn selectable(mut self, key: crate::selection::PieceKey) -> Self {
        self.select = Some(key);
        self
    }

    /// Lay out only `text[..shown]` (the reveal cursor). Must be a char boundary.
    pub fn shown(mut self, shown: usize) -> Self {
        self.shown = Some(shown);
        self
    }

    /// `line-clamp`: keep at most this many lines. TODO(N1.10): trailing ellipsis.
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = Some(lines);
        self
    }

    /// Byte ranges painted at the given opacity (0..1), for the word fade.
    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }
}

/// Break opportunities: after a whitespace run, and after `-` between alphanumerics.
fn atoms(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    let mut prev: Option<char> = None;
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|&(_, n)| n);
        let end = i + c.len_utf8();
        let after_space = c.is_whitespace() && next.is_some_and(|n| !n.is_whitespace());
        let after_hyphen = c == '-'
            && prev.is_some_and(char::is_alphanumeric)
            && next.is_some_and(char::is_alphanumeric);
        if c == '\n' || after_space || after_hyphen {
            out.push(start..end);
            start = end;
        }
        prev = Some(c);
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

fn text_run(run: &RichRun, len: usize, alpha: f32) -> TextRun {
    TextRun {
        len,
        font: run.font.clone(),
        color: run.color.opacity(alpha),
        background_color: None,
        underline: run.underline.then(|| gpui_kit::UnderlineStyle {
            thickness: px(1.),
            color: Some(run.color.opacity(alpha)),
            wavy: false,
        }),
        strikethrough: run.strikethrough.then(|| gpui_kit::StrikethroughStyle {
            thickness: px(1.),
            color: Some(run.color.opacity(alpha)),
        }),
    }
}

/// Run index and run-local range for each byte span that the runs cover.
fn run_spans(runs: &[RichRun], limit: usize) -> Vec<(usize, Range<usize>)> {
    let mut out = Vec::new();
    let mut at = 0;
    for (i, r) in runs.iter().enumerate() {
        let end = (at + r.len).min(limit);
        if at >= limit {
            break;
        }
        if end > at {
            out.push((i, at..end));
        }
        at += r.len;
    }
    out
}

fn layout(text: &str, runs: &[RichRun], max_width: Option<f32>, window: &mut Window) -> Vec<Line> {
    // Per-run shaping gives each byte's x within its run; fragments use differences.
    let spans = run_spans(runs, text.len());
    let mut shaped: Vec<(usize, Range<usize>, gpui_kit::ShapedLine)> = Vec::new();
    for (ri, range) in &spans {
        // Shape each run line by line (shape_line rejects newlines).
        let mut start = range.start;
        for piece in text[range.clone()].split_inclusive('\n') {
            let end = start + piece.len();
            let body = piece.strip_suffix('\n').unwrap_or(piece);
            let r = &runs[*ri];
            let line = window.text_system().shape_line(
                SharedString::from(body.to_string()),
                px(r.size),
                &[text_run(r, body.len(), 1.0)],
                None,
            );
            shaped.push((*ri, start..start + body.len(), line));
            start = end;
        }
    }
    let seg_width = |range: Range<usize>| -> f32 {
        // Sum over shaped segments intersecting the range.
        let mut w = 0.0;
        for (_, r, line) in &shaped {
            let s = range.start.max(r.start);
            let e = range.end.min(r.end);
            if s < e {
                w += f32::from(line.x_for_index(e - r.start))
                    - f32::from(line.x_for_index(s - r.start));
            }
        }
        w
    };

    let mut lines = vec![Line::default()];
    let mut x = 0.0f32;
    let push_range = |lines: &mut Vec<Line>, x: &mut f32, range: Range<usize>| {
        for (ri, rr) in run_spans(runs, text.len()) {
            let s = range.start.max(rr.start);
            let e = range.end.min(rr.end);
            if s >= e {
                continue;
            }
            let w = seg_width(s..e);
            let line = lines.last_mut().expect("line");
            match line.frags.last_mut() {
                Some(f) if f.run == ri && f.range.end == s => {
                    f.range.end = e;
                    f.width += w;
                }
                _ => line.frags.push(Frag {
                    run: ri,
                    range: s..e,
                    x: *x,
                    width: w,
                }),
            }
            *x += w;
        }
    };
    for atom in atoms(text) {
        let s = &text[atom.clone()];
        let hard_break = s.ends_with('\n');
        let body = atom.start..atom.end - usize::from(hard_break);
        let visible_end = body.start + text[body.clone()].trim_end().len();
        let w_visible = seg_width(body.start..visible_end);
        if let Some(max) = max_width
            && x > 0.0
            && x + w_visible > max + 0.5
        {
            lines.push(Line::default());
            x = 0.0;
        }
        match max_width {
            Some(max) if w_visible > max + 0.5 => {
                // Break inside the word between characters.
                let mut seg_start = body.start;
                for (i, c) in text[body.clone()].char_indices() {
                    let at = body.start + i;
                    let next = at + c.len_utf8();
                    if x + seg_width(seg_start..next) > max + 0.5 && at > seg_start {
                        push_range(&mut lines, &mut x, seg_start..at);
                        lines.push(Line::default());
                        x = 0.0;
                        seg_start = at;
                    }
                }
                push_range(&mut lines, &mut x, seg_start..body.end);
            }
            _ => push_range(&mut lines, &mut x, body),
        }
        if hard_break {
            lines.push(Line::default());
            x = 0.0;
        }
    }
    lines
}

impl Element for RichText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let shown = self.shown.unwrap_or(self.text.len()).min(self.text.len());
        let text: SharedString = if shown < self.text.len() {
            SharedString::from(self.text[..shown].to_string())
        } else {
            self.text.clone()
        };
        let runs = self.runs.clone();
        let measured = self.measured.clone();
        let line_height = self.line_height;
        let max_lines = self.max_lines;
        let style = Style::default();
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.map(f32::from).or(match available.width {
                AvailableSpace::Definite(w) => Some(f32::from(w)),
                _ => None,
            });
            let mut lines = layout(&text, &runs, width, window);
            if let Some(max) = max_lines {
                lines.truncate(max.max(1));
            }
            let content_w = lines
                .iter()
                .map(|l| l.frags.last().map_or(0.0, |f| f.x + f.width))
                .fold(0.0f32, f32::max);
            let h = lines.len() as f32 * line_height;
            *measured.borrow_mut() = Measured { lines };
            // Shrink-to-fit like an inline box; a block parent stretches it to the full width.
            size(px(known.width.map_or(content_w, f32::from)), px(h))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let measured = self.measured.borrow();
        let lh = self.line_height;
        // One baseline for the whole line, from the strut (the largest run's font): Chrome
        // aligns inline boxes on the parent's baseline with half-leading from the fixed
        // line-height, so 13 px code inside 14 px prose sits on the prose baseline.
        let Some(strut) = self
            .runs
            .iter()
            .max_by(|a, b| a.size.total_cmp(&b.size))
            .cloned()
        else {
            return;
        };
        let (strut_ascent, strut_descent) = metrics(&strut, window);
        let baseline = (lh - strut_ascent - strut_descent) / 2.0 + strut_ascent;
        let selected = self.register_selectable(bounds, &measured, cx);
        if let Some((range, color)) = selected {
            self.paint_selection(bounds, &measured, range, color, window);
        }
        for (li, line) in measured.lines.iter().enumerate() {
            let top = bounds.origin.y + px(li as f32 * lh);
            // Trailing whitespace at a soft line end is not drawn.
            let last_visible = line
                .frags
                .iter()
                .rposition(|f| !self.text[f.range.clone()].trim().is_empty());
            for (fi, frag) in line.frags.iter().enumerate() {
                let run = &self.runs[frag.run];
                let mut range = frag.range.clone();
                if Some(fi) == last_visible {
                    range.end = range.start + self.text[range.clone()].trim_end().len();
                }
                if range.is_empty() || last_visible.is_none_or(|lv| fi > lv) {
                    continue;
                }
                let (ascent, descent) = metrics(run, window);
                // Where `ShapedLine::paint` would put this run's baseline, moved onto the line's.
                let own_baseline = (lh - ascent - descent) / 2.0 + ascent;
                let origin = point(
                    bounds.origin.x + px(frag.x),
                    top + px(baseline - own_baseline),
                );
                if let Some(bg) = run.background {
                    // The inline box's content area: the run font's ascent and descent.
                    let width = if Some(fi) == last_visible {
                        frag.width - trailing_width(&self.text, frag, &range, run, window)
                    } else {
                        frag.width
                    };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(origin.x, top + px(baseline - ascent)),
                            size(px(width), px(ascent + descent)),
                        ),
                        bg,
                    ));
                }
                // Split by ink so fading words paint with their opacity.
                let mut runs: Vec<TextRun> = Vec::new();
                let mut at = range.start;
                while at < range.end {
                    let (alpha, until) = ink_at(&self.ink, at, range.end);
                    runs.push(text_run(run, until - at, alpha));
                    at = until;
                }
                let shaped = window.text_system().shape_line(
                    SharedString::from(self.text[range.clone()].to_string()),
                    px(run.size),
                    &runs,
                    None,
                );
                let _ = shaped.paint(origin, px(lh), TextAlign::Left, None, window, cx);
            }
        }
    }
}

impl RichText {
    /// Record where this block painted; its selected bytes and the highlight colour, if any.
    fn register_selectable(
        &self,
        bounds: Bounds<Pixels>,
        measured: &Measured,
        cx: &App,
    ) -> Option<(Range<usize>, Hsla)> {
        let key = self.select?;
        let selections = cx.try_global::<crate::selection::Selections>()?;
        let mut state = selections.0.borrow_mut();
        let lines = measured
            .lines
            .iter()
            .map(|line| {
                line.frags
                    .iter()
                    .map(|f| {
                        let run = &self.runs[f.run];
                        crate::selection::FragGeo {
                            range: f.range.clone(),
                            x: f.x,
                            width: f.width,
                            font: run.font.clone(),
                            size: run.size,
                        }
                    })
                    .collect()
            })
            .collect();
        state.register(
            key,
            crate::selection::Piece {
                bounds,
                line_height: self.line_height,
                lines,
                text: self.text.clone(),
            },
        );
        let range = state.selected_in(key, self.text.len())?;
        Some((range, state.color))
    }

    /// The highlight behind the selected bytes, one rectangle per line.
    fn paint_selection(
        &self,
        bounds: Bounds<Pixels>,
        measured: &Measured,
        range: Range<usize>,
        color: Hsla,
        window: &mut Window,
    ) {
        let lh = self.line_height;
        for (li, line) in measured.lines.iter().enumerate() {
            let mut span: Option<(f32, f32)> = None;
            for frag in &line.frags {
                let s = range.start.max(frag.range.start);
                let e = range.end.min(frag.range.end);
                if s >= e {
                    continue;
                }
                let run = &self.runs[frag.run];
                let x0 = frag.x + prefix_width(&self.text, frag.range.start..s, run, window);
                let x1 = frag.x + prefix_width(&self.text, frag.range.start..e, run, window);
                span = Some(span.map_or((x0, x1), |(a, b)| (a.min(x0), b.max(x1))));
            }
            if let Some((x0, x1)) = span {
                window.paint_quad(fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + px(x0),
                            bounds.origin.y + px(li as f32 * lh),
                        ),
                        size(px(x1 - x0), px(lh)),
                    ),
                    color,
                ));
            }
        }
    }
}

/// The width of `text[range]` in `run`'s font.
fn prefix_width(text: &str, range: Range<usize>, run: &RichRun, window: &mut Window) -> f32 {
    if range.is_empty() {
        return 0.;
    }
    let body = &text[range];
    let line = window.text_system().shape_line(
        SharedString::from(body.to_string()),
        px(run.size),
        &[text_run(run, body.len(), 1.0)],
        None,
    );
    f32::from(line.width())
}

/// Ascent and descent (both positive) of a run's font at its size.
fn metrics(run: &RichRun, window: &Window) -> (f32, f32) {
    let ts = window.text_system();
    let id = ts.resolve_font(&run.font);
    (
        f32::from(ts.ascent(id, px(run.size))).abs(),
        f32::from(ts.descent(id, px(run.size))).abs(),
    )
}

fn trailing_width(
    text: &str,
    frag: &Frag,
    visible: &Range<usize>,
    run: &RichRun,
    window: &mut Window,
) -> f32 {
    if visible.end >= frag.range.end {
        return 0.0;
    }
    let tail = &text[visible.end..frag.range.end];
    let line = window.text_system().shape_line(
        SharedString::from(tail.to_string()),
        px(run.size),
        &[text_run(run, tail.len(), 1.0)],
        None,
    );
    f32::from(line.width())
}

/// Opacity at byte `at` and where that opacity ends (bounded by `limit`).
fn ink_at(ink: &[(Range<usize>, f32)], at: usize, limit: usize) -> (f32, usize) {
    let mut until = limit;
    for (r, a) in ink {
        if r.contains(&at) {
            return (*a, r.end.min(limit));
        }
        if r.start > at {
            until = until.min(r.start);
        }
    }
    (1.0, until)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn break_opportunities() {
        let t = "one two  three-four\nfive";
        let parts: Vec<&str> = atoms(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(parts, ["one ", "two  ", "three-", "four\n", "five"]);
        assert_eq!(atoms("a -b"), vec![0..2, 2..4]);
    }

    #[test]
    fn ink_ranges() {
        let ink = vec![(4..8, 0.5), (10..12, 0.2)];
        assert_eq!(ink_at(&ink, 0, 20), (1.0, 4));
        assert_eq!(ink_at(&ink, 5, 20), (0.5, 8));
        assert_eq!(ink_at(&ink, 8, 20), (1.0, 10));
        assert_eq!(ink_at(&ink, 11, 20), (0.2, 12));
    }
}
