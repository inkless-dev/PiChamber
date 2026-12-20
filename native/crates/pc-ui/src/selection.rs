//! Text selection across the transcript's [`RichText`](crate::RichText) blocks, as a browser
//! selects across a page: press, drag, copy. Each selectable block registers where it painted
//! under an ordered key (list item, then position within it), so a selection runs in document
//! order even when one end has scrolled out of view. The app owns the mouse and key handling;
//! this module keeps the state, hit-tests and builds the copied text.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{Bounds, Font, Global, Pixels, Point, SharedString, TextRun, Window, px};

/// Document order: list item, then the block's position within it.
pub type PieceKey = (u32, u32);

/// A place in the text: a block and a byte offset in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Caret {
    pub key: PieceKey,
    pub offset: usize,
}

/// One fragment of a laid-out line: its bytes, x and width, and how it was shaped.
#[derive(Debug, Clone)]
pub struct FragGeo {
    pub range: Range<usize>,
    pub x: f32,
    pub width: f32,
    pub font: Font,
    pub size: f32,
}

/// Where a block painted, and its text.
#[derive(Debug, Clone)]
pub struct Piece {
    pub bounds: Bounds<Pixels>,
    pub line_height: f32,
    pub lines: Vec<Vec<FragGeo>>,
    pub text: SharedString,
}

#[derive(Default)]
pub struct TextSelection {
    /// The latest geometry and text of every block painted since the transcript loaded.
    pieces: BTreeMap<PieceKey, Piece>,
    /// Blocks painted this frame (the only ones a pointer can hit).
    painted: HashSet<PieceKey>,
    anchor: Option<Caret>,
    head: Option<Caret>,
    pub dragging: bool,
    /// The highlight behind selected text (`::selection`), set from the theme.
    pub color: gpui_kit::Hsla,
}

/// The window's selection, shared by the blocks (paint) and the app (events).
#[derive(Clone, Default)]
pub struct Selections(pub Rc<RefCell<TextSelection>>);

impl Global for Selections {}

impl TextSelection {
    /// A new frame starts: nothing painted yet.
    pub fn begin_frame(&mut self) {
        self.painted.clear();
    }

    /// The transcript changed under the keys (another session, older history in front):
    /// drop everything.
    pub fn reset(&mut self) {
        self.pieces.clear();
        self.painted.clear();
        self.clear();
    }

    pub fn register(&mut self, key: PieceKey, piece: Piece) {
        self.painted.insert(key);
        self.pieces.insert(key, piece);
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.head = None;
        self.dragging = false;
    }

    /// Press: the selection collapses to `at` and follows the pointer.
    pub fn start(&mut self, at: Caret) {
        self.anchor = Some(at);
        self.head = Some(at);
        self.dragging = true;
    }

    /// Drag: move the free end; `true` when it moved.
    pub fn extend(&mut self, at: Caret) -> bool {
        let moved = self.head != Some(at);
        self.head = Some(at);
        moved
    }

    /// The selected span, in document order; `None` when empty.
    pub fn range(&self) -> Option<(Caret, Caret)> {
        let (a, h) = (self.anchor?, self.head?);
        let (s, e) = if a <= h { (a, h) } else { (h, a) };
        (s != e).then_some((s, e))
    }

    pub fn is_empty(&self) -> bool {
        self.range().is_none()
    }

    /// The selected bytes of one block, if any.
    pub fn selected_in(&self, key: PieceKey, len: usize) -> Option<Range<usize>> {
        let (s, e) = self.range()?;
        if key < s.key || key > e.key {
            return None;
        }
        let start = if key == s.key { s.offset.min(len) } else { 0 };
        let end = if key == e.key { e.offset.min(len) } else { len };
        (start < end).then_some(start..end)
    }

    /// The selected text, blocks joined by blank lines (as a browser copies paragraphs).
    pub fn text(&self) -> Option<String> {
        let (s, e) = self.range()?;
        let parts: Vec<&str> = self
            .pieces
            .range(s.key..=e.key)
            .filter_map(|(key, piece)| {
                let r = self.selected_in(*key, piece.text.len())?;
                Some(&piece.text[r])
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// The text position under `at`: the painted block whose rows hold it, else the nearest
    /// one above or below (a drag through a gap or past the end).
    pub fn hit(&self, at: Point<Pixels>, window: &Window) -> Option<Caret> {
        let y = f32::from(at.y);
        let mut best: Option<(f32, PieceKey)> = None;
        for key in &self.painted {
            let piece = &self.pieces[key];
            let top = f32::from(piece.bounds.top());
            let bottom = f32::from(piece.bounds.bottom());
            let distance = if y < top {
                top - y
            } else if y > bottom {
                y - bottom
            } else {
                0.
            };
            if best.is_none_or(|(d, k)| distance < d || (distance == d && *key < k)) {
                best = Some((distance, *key));
            }
        }
        let (_, key) = best?;
        let piece = &self.pieces[&key];
        Some(Caret {
            key,
            offset: offset_in(piece, at, window),
        })
    }
}

/// The byte offset in `piece` nearest `at`.
fn offset_in(piece: &Piece, at: Point<Pixels>, window: &Window) -> usize {
    let top = f32::from(piece.bounds.top());
    if piece.lines.is_empty() {
        return 0;
    }
    let y = f32::from(at.y) - top;
    if y < 0. {
        return 0;
    }
    let row = (y / piece.line_height) as usize;
    let Some(line) = piece.lines.get(row) else {
        return piece.text.len();
    };
    let x = f32::from(at.x) - f32::from(piece.bounds.left());
    let (Some(first), Some(last)) = (line.first(), line.last()) else {
        return 0;
    };
    if x <= first.x {
        return first.range.start;
    }
    if x >= last.x + last.width {
        // A soft-wrapped line ends before its trailing space; a hard break before the `\n`.
        let text = &piece.text[last.range.clone()];
        return last.range.start + text.trim_end().len();
    }
    let frag = line.iter().find(|f| x < f.x + f.width).unwrap_or(last);
    let text = &piece.text[frag.range.clone()];
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(frag.size),
        &[TextRun {
            len: text.len(),
            font: frag.font.clone(),
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    frag.range.start + shaped.closest_index_for_x(px(x - frag.x))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &'static str) -> Piece {
        Piece {
            bounds: Bounds::default(),
            line_height: 20.,
            lines: Vec::new(),
            text: text.into(),
        }
    }

    #[test]
    fn a_selection_spans_blocks_in_document_order() {
        let mut s = TextSelection::default();
        s.register((1, 0), piece("first block"));
        s.register((1, 1), piece("second"));
        s.register((2, 0), piece("third block"));
        // Dragged upward: the anchor is after the head.
        s.start(Caret {
            key: (2, 0),
            offset: 5,
        });
        s.extend(Caret {
            key: (1, 0),
            offset: 6,
        });
        assert_eq!(s.selected_in((1, 0), 11), Some(6..11));
        assert_eq!(s.selected_in((1, 1), 6), Some(0..6));
        assert_eq!(s.selected_in((2, 0), 11), Some(0..5));
        assert_eq!(s.selected_in((3, 0), 4), None);
        assert_eq!(s.text().unwrap(), "block\n\nsecond\n\nthird");
    }

    #[test]
    fn a_press_without_a_drag_selects_nothing() {
        let mut s = TextSelection::default();
        s.register((1, 0), piece("text"));
        let at = Caret {
            key: (1, 0),
            offset: 2,
        };
        s.start(at);
        assert!(s.is_empty());
        assert_eq!(s.text(), None);
    }
}
