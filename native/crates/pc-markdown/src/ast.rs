//! A small render tree for one Markdown source: blocks with flattened inline runs.
//! Parsed with pulldown-cmark using the GFM extensions the React renderer (marked) supports.

use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct InlineStyle {
    pub strong: bool,
    pub em: bool,
    pub del: bool,
    pub code: bool,
    pub link: Option<Arc<str>>,
    /// The run is an image's alt text; this is its URL.
    pub image: Option<Arc<str>>,
}

/// A run of text with one style. Adjacent runs with equal style that are contiguous in the source
/// are merged. `src` is the run's byte range in the parsed source; it maps reveal and fade ranges
/// (source coordinates) onto rendered text. For entities, escapes and code spans the lengths
/// differ, and mapping clamps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub style: InlineStyle,
    pub src: Range<usize>,
}

impl Inline {
    /// Rendered byte offset within this run for source offset `at` (clamped, on a char boundary).
    pub fn rendered_offset(&self, at: usize) -> usize {
        if at <= self.src.start {
            return 0;
        }
        if at >= self.src.end {
            return self.text.len();
        }
        let mut i = (at - self.src.start).min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    /// GFM task list checkbox.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    List {
        /// `Some(start)` for ordered lists.
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    BlockQuote(Vec<Block>),
    Code {
        lang: Option<String>,
        text: String,
    },
    Rule,
    Table {
        aligns: Vec<Align>,
        head: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Html(String),
}

/// Parse a Markdown source into blocks.
pub fn parse(src: &str) -> Vec<Block> {
    let mut b = Builder::default();
    for (ev, range) in Parser::new_ext(src, options()).into_offset_iter() {
        b.at = range;
        b.event(ev);
    }
    b.finish()
}

/// A parse with the bookkeeping `IncrementalParse` needs.
pub(crate) struct Tracked {
    pub blocks: Vec<Block>,
    /// Source range of the pulldown-cmark event that produced each top-level block. `None` when
    /// the blocks could not be matched to events (never expected; disables incremental reuse).
    pub ranges: Option<Vec<Range<usize>>>,
    /// The source defines at least one link reference definition.
    pub has_refs: bool,
}

/// `parse`, also reporting each top-level block's source range and whether the source has
/// reference definitions. The blocks are exactly `parse(src)`.
pub(crate) fn parse_tracked(src: &str) -> Tracked {
    let parser = Parser::new_ext(src, options());
    let has_refs = parser.reference_definitions().iter().next().is_some();
    let mut b = Builder::default();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut depth = 0usize;
    let mut current = 0..0;
    let mut ok = true;
    for (ev, range) in parser.into_offset_iter() {
        if depth == 0 {
            current = range.clone();
        }
        match &ev {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        b.at = range;
        b.event(ev);
        let n = b.root_len();
        if n > ranges.len() + 1 {
            ok = false;
        }
        while ranges.len() < n {
            ranges.push(current.clone());
        }
    }
    let blocks = b.finish();
    let ranges = (ok && ranges.len() == blocks.len()).then_some(ranges);
    Tracked {
        blocks,
        ranges,
        has_refs,
    }
}

/// Nesting frame while building.
enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Item {
        task: Option<bool>,
        blocks: Vec<Block>,
    },
    Para(Vec<Inline>),
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Code {
        lang: Option<String>,
        text: String,
    },
    Html(String),
    Table {
        aligns: Vec<Align>,
        head: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        in_head: bool,
        row: Vec<Vec<Inline>>,
    },
    Cell(Vec<Inline>),
}

struct Builder {
    stack: Vec<Frame>,
    style: Vec<InlineStyle>,
    /// Source range of the event being handled.
    at: Range<usize>,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            stack: vec![Frame::Root(Vec::new())],
            style: vec![InlineStyle::default()],
            at: 0..0,
        }
    }
}

impl Builder {
    /// Blocks finished at the top level so far.
    fn root_len(&self) -> usize {
        match self.stack.first() {
            Some(Frame::Root(v)) => v.len(),
            _ => 0,
        }
    }

    fn style(&self) -> InlineStyle {
        self.style.last().cloned().unwrap_or_default()
    }

    fn push_style(&mut self, f: impl FnOnce(&mut InlineStyle)) {
        let mut s = self.style();
        f(&mut s);
        self.style.push(s);
    }

    /// Inline content outside a paragraph (tight list items) opens an implicit paragraph.
    fn inline_target(&mut self) -> &mut Vec<Inline> {
        let needs_para = !matches!(
            self.stack.last(),
            Some(Frame::Para(_) | Frame::Heading { .. } | Frame::Cell(_))
        );
        if needs_para {
            self.stack.push(Frame::Para(Vec::new()));
        }
        match self.stack.last_mut() {
            Some(Frame::Para(v) | Frame::Heading { content: v, .. } | Frame::Cell(v)) => v,
            _ => unreachable!(),
        }
    }

    fn text(&mut self, text: &str, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        let src = self.at.clone();
        let target = self.inline_target();
        if let Some(last) = target.last_mut()
            && last.style == style
            && last.src.end == src.start
        {
            last.text.push_str(text);
            last.src.end = src.end;
            return;
        }
        target.push(Inline {
            text: text.to_string(),
            style,
            src,
        });
    }

    /// Close an implicit paragraph before a block starts or its container ends.
    fn close_implicit_para(&mut self) {
        if matches!(self.stack.last(), Some(Frame::Para(_)))
            && let Some(Frame::Para(inl)) = self.stack.pop()
        {
            self.add_block(Block::Paragraph(inl));
        }
    }

    fn add_block(&mut self, block: Block) {
        match self.stack.last_mut() {
            Some(Frame::Root(v) | Frame::Quote(v) | Frame::Item { blocks: v, .. }) => v.push(block),
            _ => {
                // Blocks inside an unexpected frame (e.g. HTML inside a table cell): keep text.
                if let Block::Paragraph(inl) = block {
                    for i in inl {
                        let at = std::mem::replace(&mut self.at, i.src.clone());
                        self.text(&i.text, i.style);
                        self.at = at;
                    }
                }
            }
        }
    }

    fn event(&mut self, ev: Event<'_>) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => match self.stack.last_mut() {
                Some(Frame::Code { text, .. }) => text.push_str(&t),
                Some(Frame::Html(h)) => h.push_str(&t),
                _ => self.text(&t, self.style()),
            },
            Event::Code(t) => {
                let mut s = self.style();
                s.code = true;
                self.text(&t, s);
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => self.text(&t, self.style()),
            Event::Html(h) => match self.stack.last_mut() {
                Some(Frame::Html(buf)) => buf.push_str(&h),
                _ => self.text(&h, self.style()),
            },
            Event::InlineHtml(h) => self.text(&h, self.style()),
            Event::FootnoteReference(r) => self.text(&format!("[{r}]"), self.style()),
            // CommonMark `breaks: false`: a soft break is a space.
            Event::SoftBreak => self.text(" ", self.style()),
            Event::HardBreak => self.text("\n", self.style()),
            Event::Rule => {
                self.close_implicit_para();
                self.add_block(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Frame::Item { task, .. }) = self.stack.last_mut() {
                    *task = Some(done);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.close_implicit_para();
                self.stack.push(Frame::Para(Vec::new()));
            }
            Tag::Heading { level, .. } => {
                self.close_implicit_para();
                self.stack.push(Frame::Heading {
                    level: heading_level(level),
                    content: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.close_implicit_para();
                self.stack.push(Frame::Quote(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.close_implicit_para();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    CodeBlockKind::Indented => None,
                };
                self.stack.push(Frame::Code {
                    lang,
                    text: String::new(),
                });
            }
            Tag::HtmlBlock => {
                self.close_implicit_para();
                self.stack.push(Frame::Html(String::new()));
            }
            Tag::List(start) => {
                self.close_implicit_para();
                self.stack.push(Frame::List {
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => self.stack.push(Frame::Item {
                task: None,
                blocks: Vec::new(),
            }),
            Tag::Table(aligns) => {
                self.close_implicit_para();
                self.stack.push(Frame::Table {
                    aligns: aligns.into_iter().map(align).collect(),
                    head: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                    row: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(Frame::Table { in_head, .. }) = self.stack.last_mut() {
                    *in_head = true;
                }
            }
            Tag::TableRow => {}
            Tag::TableCell => self.stack.push(Frame::Cell(Vec::new())),
            Tag::Emphasis => self.push_style(|s| s.em = true),
            Tag::Strong => self.push_style(|s| s.strong = true),
            Tag::Strikethrough => self.push_style(|s| s.del = true),
            Tag::Link { dest_url, .. } => {
                let url: Arc<str> = Arc::from(dest_url.as_ref());
                self.push_style(|s| s.link = Some(url));
            }
            Tag::Image { dest_url, .. } => {
                let url: Arc<str> = Arc::from(dest_url.as_ref());
                self.push_style(|s| s.image = Some(url));
            }
            // Footnote definitions, definition lists, metadata, super/subscript: render contents.
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if let Some(Frame::Para(inl)) = self.stack.pop() {
                    self.add_block(Block::Paragraph(inl));
                }
            }
            TagEnd::Heading(_) => {
                if let Some(Frame::Heading { level, content }) = self.stack.pop() {
                    self.add_block(Block::Heading { level, content });
                }
            }
            TagEnd::BlockQuote(_) => {
                self.close_implicit_para();
                if let Some(Frame::Quote(blocks)) = self.stack.pop() {
                    self.add_block(Block::BlockQuote(blocks));
                }
            }
            TagEnd::CodeBlock => {
                if let Some(Frame::Code { lang, text }) = self.stack.pop() {
                    self.add_block(Block::Code { lang, text });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(Frame::Html(h)) = self.stack.pop() {
                    self.add_block(Block::Html(h));
                }
            }
            TagEnd::Item => {
                self.close_implicit_para();
                if let Some(Frame::Item { task, blocks }) = self.stack.pop()
                    && let Some(Frame::List { items, .. }) = self.stack.last_mut()
                {
                    items.push(ListItem { task, blocks });
                }
            }
            TagEnd::List(_) => {
                self.close_implicit_para();
                if let Some(Frame::List { start, items }) = self.stack.pop() {
                    self.add_block(Block::List { start, items });
                }
            }
            TagEnd::TableCell => {
                if let Some(Frame::Cell(inl)) = self.stack.pop()
                    && let Some(Frame::Table { row, .. }) = self.stack.last_mut()
                {
                    row.push(inl);
                }
            }
            TagEnd::TableHead => {
                if let Some(Frame::Table {
                    head, in_head, row, ..
                }) = self.stack.last_mut()
                {
                    *head = std::mem::take(row);
                    *in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(Frame::Table {
                    rows, row, in_head, ..
                }) = self.stack.last_mut()
                    && !*in_head
                {
                    rows.push(std::mem::take(row));
                }
            }
            TagEnd::Table => {
                if let Some(Frame::Table {
                    aligns, head, rows, ..
                }) = self.stack.pop()
                {
                    self.add_block(Block::Table { aligns, head, rows });
                }
            }
            TagEnd::Image if self.style.len() > 1 => {
                // `![](url)` has no alt text: keep the image as an empty run.
                let style = self.style();
                let src = self.at.clone();
                let target = self.inline_target();
                if target.last().is_none_or(|last| last.style != style) {
                    target.push(Inline {
                        text: String::new(),
                        style,
                        src,
                    });
                }
                self.style.pop();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link
                if self.style.len() > 1 =>
            {
                self.style.pop();
            }
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.close_implicit_para();
        // Unbalanced frames can't happen with pulldown-cmark, but never lose content.
        while self.stack.len() > 1 {
            match self.stack.pop() {
                Some(Frame::Para(inl)) => self.add_block(Block::Paragraph(inl)),
                Some(Frame::Code { lang, text }) => self.add_block(Block::Code { lang, text }),
                _ => {}
            }
        }
        match self.stack.pop() {
            Some(Frame::Root(blocks)) => blocks,
            _ => Vec::new(),
        }
    }
}

fn heading_level(l: HeadingLevel) -> u8 {
    match l {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn align(a: Alignment) -> Align {
    match a {
        Alignment::None => Align::None,
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> (String, InlineStyle) {
        (text.into(), InlineStyle::default())
    }

    fn strip(inl: &[Inline]) -> Vec<(String, InlineStyle)> {
        inl.iter()
            .map(|i| (i.text.clone(), i.style.clone()))
            .collect()
    }

    fn strip_blocks(blocks: &[Block]) -> Vec<Vec<(String, InlineStyle)>> {
        blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph(i) | Block::Heading { content: i, .. } => strip(i),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn images_keep_their_url_and_alt_text() {
        let blocks =
            parse("See ![a chart](https://x.test/c.png) and ![](data:image/png;base64,AA==)");
        let Block::Paragraph(inl) = &blocks[0] else {
            panic!("paragraph")
        };
        let images: Vec<_> = inl
            .iter()
            .filter_map(|i| Some((i.text.as_str(), i.style.image.as_deref()?)))
            .collect();
        assert_eq!(
            images,
            [
                ("a chart", "https://x.test/c.png"),
                ("", "data:image/png;base64,AA==")
            ]
        );
        assert!(inl.iter().all(|i| i.style.link.is_none()));
    }

    #[test]
    fn paragraphs_headings_and_inline_styles() {
        let src = "# Title\n\nSome **bold** and `code`\nnext line.";
        let blocks = parse(src);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, .. }));
        assert_eq!(strip_blocks(&blocks)[0], vec![plain("Title")]);
        let Block::Paragraph(inl) = &blocks[1] else {
            panic!()
        };
        assert_eq!(strip(inl)[0], plain("Some "));
        assert!(inl[1].style.strong && inl[1].text == "bold");
        assert!(inl[3].style.code && inl[3].text == "code");
        assert_eq!(strip(inl)[4], plain(" next line."), "soft break is a space");
        // Source ranges point back into the source.
        assert_eq!(&src[inl[1].src.clone()], "bold");
        assert_eq!(&src[inl[4].src.clone()], "\nnext line.");
    }

    #[test]
    fn rendered_offsets_clamp_into_runs() {
        let src = "a `code` b";
        let Block::Paragraph(inl) = &parse(src)[0] else {
            panic!()
        };
        let code = &inl[1];
        assert_eq!(code.text, "code");
        assert_eq!(code.rendered_offset(0), 0);
        assert_eq!(code.rendered_offset(code.src.end), 4);
        let a = &inl[0];
        assert_eq!(a.rendered_offset(1), 1);
    }

    #[test]
    fn tight_lists_get_implicit_paragraphs() {
        let blocks = parse("- one\n- two `x`\n\n1. a\n2. b\n");
        let Block::List { start: None, items } = &blocks[0] else {
            panic!("{blocks:?}")
        };
        assert_eq!(items.len(), 2);
        assert_eq!(strip_blocks(&items[0].blocks), vec![vec![plain("one")]]);
        assert!(matches!(&blocks[1], Block::List { start: Some(1), items } if items.len() == 2));
    }

    #[test]
    fn code_quote_table_and_tasks() {
        let src =
            "```ts\nlet a = 1;\n```\n\n> quoted\n\n| a | b |\n|:--|--:|\n| 1 | 2 |\n\n- [x] done\n";
        let blocks = parse(src);
        assert_eq!(
            blocks[0],
            Block::Code {
                lang: Some("ts".into()),
                text: "let a = 1;\n".into()
            }
        );
        let Block::BlockQuote(inner) = &blocks[1] else {
            panic!()
        };
        assert_eq!(strip_blocks(inner), vec![vec![plain("quoted")]]);
        let Block::Table { aligns, head, rows } = &blocks[2] else {
            panic!()
        };
        assert_eq!(aligns, &[Align::Left, Align::Right]);
        assert_eq!(head.len(), 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(strip(&rows[0][1]), vec![plain("2")]);
        let Block::List { items, .. } = &blocks[3] else {
            panic!()
        };
        assert_eq!(items[0].task, Some(true));
    }

    #[test]
    fn unclosed_fence_is_code_to_the_end() {
        let blocks = parse("intro\n\n```rust\nfn main() {");
        assert!(matches!(&blocks[1], Block::Code { text, .. } if text == "fn main() {"));
    }
}
