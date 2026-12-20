//! The diff under an opened file in the Git panel (`MultiFileDiffEntry` body,
//! `InlineDiffViewer` over `@pierre/diffs`): loading, and the unified rows.
//!
//! A file's patch is fetched with `GET /api/git/diff` (3 lines of context) for the scope's
//! source, parsed, laid out and highlighted on a worker, so the UI thread only paints. A newer
//! status refetches only the files whose status changed, and the old diff stays up meanwhile.

use std::collections::HashMap;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Window, div, font, px,
};
use pc_diff::{BuildOptions, DiffRows, FileDiff, HighlightCache, LineKind, RowKind, ViewState};
use pc_git::model::GitDiffSource;
use pc_git::{ChangeScope, GitStatusFile};
use pc_ui::rich_text::{RichRun, RichText};
use pc_ui::{Palette, Typo, TypoExt as _};

/// The diff source a scope reads (`getFileDiffSelection`): All compares with HEAD.
pub fn source_for(scope: ChangeScope) -> GitDiffSource {
    match scope {
        ChangeScope::Staged => GitDiffSource::Staged,
        ChangeScope::Working => GitDiffSource::Unstaged,
        _ => GitDiffSource::Head,
    }
}

/// What a file's status looked like when its diff was fetched; a change means refetch.
pub fn signature(file: &GitStatusFile, stat: Option<(u64, u64)>) -> String {
    format!("{}|{}|{:?}", file.index, file.working_dir, stat)
}

/// A parsed, laid-out, highlighted file diff.
pub struct LoadedDiff {
    pub file: FileDiff,
    pub rows: DiffRows,
    pub highlight: HighlightCache,
}

impl std::fmt::Debug for LoadedDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedDiff")
            .field("file", &self.file.name)
            .field("rows", &self.rows.len())
            .finish()
    }
}

/// Parse `patch` for `path` and prepare it for painting. Pure; runs on a worker.
pub fn prepare(path: &str, patch: &str) -> LoadedDiff {
    let file = pc_diff::parse_patch(patch)
        .into_iter()
        .next()
        .unwrap_or_else(|| FileDiff::empty(path));
    // Large diffs are held back by the panel ("Render anyway"), so the rows are always built.
    let opts = BuildOptions {
        file_headers: false,
        large_diff_changed_lines: None,
        ..BuildOptions::default()
    };
    let rows = DiffRows::build(std::slice::from_ref(&file), &ViewState::default(), &opts);
    let mut highlight = HighlightCache::new();
    highlight.highlight_blocking(std::slice::from_ref(&file), &rows, 0..rows.len(), |f, _| {
        pc_diff::language_for_path(&f.name)
    });
    LoadedDiff {
        file,
        rows,
        highlight,
    }
}

/// A diff fetch that landed (`Live::git_diff`).
#[derive(Debug)]
pub struct DiffReply {
    pub directory: String,
    pub path: String,
    pub source: GitDiffSource,
    pub signature: String,
    pub result: Result<LoadedDiff, String>,
}

#[derive(Debug)]
pub enum DiffState {
    Loading,
    Ready(Box<LoadedDiff>),
    Failed(String),
}

/// One file's diff in one source.
#[derive(Debug)]
pub struct DiffEntry {
    pub state: DiffState,
    /// The status signature it was asked for.
    pub signature: String,
    /// A refetch is in flight (the shown diff is from an older status).
    pub refreshing: bool,
}

/// `GitDiffSource` as a map key.
fn tag(source: GitDiffSource) -> u8 {
    match source {
        GitDiffSource::Unstaged => 0,
        GitDiffSource::Staged => 1,
        GitDiffSource::Head => 2,
    }
}

/// Diffs by `(path, source)`.
#[derive(Debug, Default)]
pub struct Diffs {
    entries: HashMap<(String, u8), DiffEntry>,
}

impl Diffs {
    pub fn get(&self, path: &str, source: GitDiffSource) -> Option<&DiffEntry> {
        self.entries.get(&(path.to_owned(), tag(source)))
    }

    /// Whether to fetch `path` now: never loaded, failed and retried, or its status changed.
    /// Marks it in flight.
    pub fn want(&mut self, path: &str, source: GitDiffSource, signature: &str) -> bool {
        let key = (path.to_owned(), tag(source));
        match self.entries.get_mut(&key) {
            None => {
                self.entries.insert(
                    key,
                    DiffEntry {
                        state: DiffState::Loading,
                        signature: signature.to_owned(),
                        refreshing: false,
                    },
                );
                true
            }
            Some(e) if e.refreshing || matches!(e.state, DiffState::Loading) => false,
            Some(e) if e.signature != signature => {
                e.signature = signature.to_owned();
                e.refreshing = true;
                true
            }
            Some(_) => false,
        }
    }

    /// "Retry" after a failure.
    pub fn retry(&mut self, path: &str, source: GitDiffSource) {
        self.entries.remove(&(path.to_owned(), tag(source)));
    }

    /// A fetch landed; `false` when it is stale (the entry was dropped meanwhile).
    pub fn settle(
        &mut self,
        path: &str,
        source: GitDiffSource,
        signature: &str,
        result: Result<LoadedDiff, String>,
    ) -> bool {
        let Some(e) = self.entries.get_mut(&(path.to_owned(), tag(source))) else {
            return false;
        };
        if e.signature != signature {
            return false;
        }
        e.refreshing = false;
        e.state = match result {
            Ok(d) => DiffState::Ready(Box::new(d)),
            // A failed refresh keeps the diff it had.
            Err(msg) => match std::mem::replace(&mut e.state, DiffState::Loading) {
                DiffState::Ready(d) => DiffState::Ready(d),
                _ => DiffState::Failed(msg),
            },
        };
        true
    }
}

/// `--text-code` on desktop and Pierre's `--diffs-line-height`.
const CODE_SIZE: f32 = 13.;
const LINE: f32 = 24.;
/// Diffs with more changed lines wait for "Render anyway" (`LARGE_DIFF_CHANGED_LINES`).
pub const LARGE_DIFF: u32 = 500;

/// Colours for one diff, from the theme (`textMateThemeFromAppTheme`, Pierre's CSS).
struct Colors {
    bg: Hsla,
    fg: Hsla,
    number: Hsla,
    added: Hsla,
    removed: Hsla,
    added_line: Hsla,
    removed_line: Hsla,
    added_gutter: Hsla,
    removed_gutter: Hsla,
}

impl Colors {
    fn new(p: &Palette) -> Self {
        use pc_ui::popover::mix;
        let bg = p.c("background");
        let fg = p.c("foreground");
        let added = p.c("status-success");
        let removed = p.c("status-error");
        // `color-mix(in lab, bg 88%|80%, base)` for lines, `91%|85%` for the number gutter.
        let (line, gutter) = if p.dark { (0.80, 0.85) } else { (0.88, 0.91) };
        Self {
            bg,
            fg,
            number: mix(fg, bg, 0.65),
            added,
            removed,
            added_line: mix(bg, added, line),
            removed_line: mix(bg, removed, line),
            added_gutter: mix(bg, added, gutter),
            removed_gutter: mix(bg, removed, gutter),
        }
    }
}

fn token_color(t: pc_markdown::highlight::Token, p: &Palette) -> Hsla {
    use pc_markdown::highlight::Token;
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
    p.try_c(name)
        .or_else(|| p.try_c("syntax-variable"))
        .unwrap_or_else(|| p.c("foreground"))
}

fn run(len: usize, mono: &SharedString, color: Hsla, bold: bool, italic: bool) -> RichRun {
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
        size: CODE_SIZE,
        color,
        background: None,
        underline: false,
        strikethrough: false,
    }
}

/// One line's text runs: its highlight spans, or plain.
fn line_runs(
    text: &str,
    spans: Option<&[pc_markdown::highlight::Span]>,
    mono: &SharedString,
    p: &Palette,
    plain: Hsla,
) -> Vec<RichRun> {
    let mut runs = Vec::new();
    match spans {
        Some(spans) if !text.is_empty() => {
            let mut at = 0;
            for s in spans {
                let end = s.range.end.min(text.len());
                if s.range.start >= end {
                    continue;
                }
                if s.range.start > at {
                    runs.push(run(s.range.start - at, mono, plain, false, false));
                }
                runs.push(run(
                    end - s.range.start,
                    mono,
                    token_color(s.token, p),
                    s.style.bold,
                    s.style.italic,
                ));
                at = end;
            }
            if at < text.len() {
                runs.push(run(text.len() - at, mono, plain, false, false));
            }
        }
        _ => runs.push(run(text.len(), mono, plain, false, false)),
    }
    runs
}

/// The width of one monospace character at the code size.
pub fn ch_width(mono: &SharedString, window: &Window) -> f32 {
    let ts = window.text_system();
    let id = ts.resolve_font(&font(mono.clone()));
    ts.advance(id, px(CODE_SIZE), 'm')
        .map(|s| f32::from(s.width))
        .unwrap_or(CODE_SIZE * 0.6)
}

/// The rows of a loaded diff, unified, lines wrapping (the web UI's defaults).
pub fn unified(
    d: &LoadedDiff,
    ch: f32,
    mono: &SharedString,
    sans: &SharedString,
    p: &Palette,
) -> AnyElement {
    let c = Colors::new(p);
    let digits = d
        .rows
        .rows
        .iter()
        .filter_map(|r| match &r.kind {
            RowKind::Unified(u) => Some(u.cell.number),
            _ => None,
        })
        .max()
        .unwrap_or(1)
        .to_string()
        .len()
        .max(4) as f32;
    // `padding-left: 2ch`, the number (`min-width: 4ch`), `padding-right: 1ch`, then a 2 px
    // `border-right` in the background.
    let gutter = (2. + digits + 1.) * ch + 2.;
    let fingerprint = d.file.fingerprint();
    let mut list = div()
        .flex()
        .flex_col()
        .w_full()
        .bg(c.bg)
        .font_family(mono.clone());
    for row in &d.rows.rows {
        let el = match &row.kind {
            RowKind::Unified(u) => {
                let (line_bg, gutter_bg, number, sign) = match u.cell.kind {
                    LineKind::Addition => (
                        Some(c.added_line),
                        Some(c.added_gutter),
                        c.added,
                        Some(("+", c.added)),
                    ),
                    LineKind::Deletion => (
                        Some(c.removed_line),
                        Some(c.removed_gutter),
                        c.removed,
                        Some(("-", c.removed)),
                    ),
                    _ => (None, None, c.number, None),
                };
                let text = u.cell.text.as_str();
                let spans = d
                    .highlight
                    .spans_with_fingerprint(&d.file, fingerprint, &u.cell);
                let runs = line_runs(text, spans, mono, p, c.fg);
                div()
                    .flex()
                    .w_full()
                    .min_h(px(LINE))
                    .when_some(line_bg, |d, bg| d.bg(bg))
                    .child(
                        div()
                            .flex_none()
                            .w(px(gutter))
                            .pl(px(2. * ch))
                            .pr(px(ch + 2.))
                            .flex()
                            .justify_end()
                            .text_size(px(CODE_SIZE))
                            .line_height(px(LINE))
                            .text_color(number)
                            .when_some(gutter_bg, |d, bg| d.bg(bg))
                            .child(u.cell.number.to_string()),
                    )
                    .child(div().w(px(2.)).flex_none().bg(c.bg))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .pl(px(2. * ch))
                            .pr(px(ch))
                            .when_some(sign, |d, (sign, color)| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .w(px(ch))
                                        .text_size(px(CODE_SIZE))
                                        .line_height(px(LINE))
                                        .text_color(color)
                                        .child(sign),
                                )
                            })
                            .child(RichText::new(text.to_string(), runs, LINE)),
                    )
                    .into_any_element()
            }
            RowKind::Separator(sep) => div()
                .h(px(LINE))
                .w_full()
                .flex()
                .items_center()
                .bg(c.bg)
                .pl(px(gutter - ch))
                .text_size(px(12.))
                .line_height(px(12.))
                .text_color(c.number)
                .font_family(sans.clone())
                .child(div().truncate().child(sep.label()))
                .into_any_element(),
            RowKind::NoNewline { .. } => div()
                .h(px(LINE))
                .flex()
                .items_center()
                .pl(px(gutter + 2. * ch))
                .text_size(px(12.))
                .text_color(c.number)
                .child("No newline at end of file")
                .into_any_element(),
            RowKind::Binary => binary(p),
            // Split rows and file headers are not used here.
            _ => continue,
        };
        list = list.child(el);
    }
    list.into_any_element()
}

/// `BinaryDiffPlaceholder`.
fn binary(p: &Palette) -> AnyElement {
    div()
        .p_3()
        .child(
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(p.c("border/60"))
                .bg(p.c("background"))
                .px_3()
                .py_2()
                .typo(Typo::Meta)
                .text_color(p.c("muted-foreground"))
                .child("Content of this file cannot be viewed."),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/NOTES.md b/NOTES.md\nnew file mode 100644\nindex 0000000..3b18e51\n--- /dev/null\n+++ b/NOTES.md\n@@ -0,0 +1,2 @@\n+# Notes\n+hello\n";

    #[test]
    fn a_patch_becomes_rows() {
        let d = prepare("NOTES.md", PATCH);
        assert_eq!(&*d.file.name, "NOTES.md");
        assert_eq!(d.file.stats().additions, 2);
        assert!(d.rows.len() >= 2);
    }

    #[test]
    fn fetches_once_then_again_when_the_status_changes() {
        let mut diffs = Diffs::default();
        let src = GitDiffSource::Head;
        assert!(diffs.want("a", src, "s1"));
        assert!(!diffs.want("a", src, "s1"));
        assert!(diffs.settle("a", src, "s1", Ok(prepare("a", PATCH))));
        assert!(!diffs.want("a", src, "s1"));
        assert!(diffs.want("a", src, "s2"));
        // The old diff stays while the new one loads.
        assert!(matches!(
            diffs.get("a", src).unwrap().state,
            DiffState::Ready(_)
        ));
        // A reply for the old signature is ignored.
        assert!(!diffs.settle("a", src, "s1", Err("x".into())));
        assert!(diffs.settle("a", src, "s2", Err("boom".into())));
        assert!(matches!(
            diffs.get("a", src).unwrap().state,
            DiffState::Ready(_)
        ));
        diffs.retry("a", src);
        assert!(diffs.want("a", src, "s2"));
        assert!(diffs.settle("a", src, "s2", Err("boom".into())));
        assert!(matches!(
            diffs.get("a", src).unwrap().state,
            DiffState::Failed(_)
        ));
    }
}
