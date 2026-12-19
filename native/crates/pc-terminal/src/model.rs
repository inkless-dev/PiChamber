//! The terminal model: `alacritty_terminal`'s grid and VT parser, with no
//! PTY. Bytes arrive from the server ([`Terminal::feed`]); the view paints
//! [`GridSnapshot`]s and skips lines the [`Damage`] says are unchanged.
//!
//! Behaviour follows the browser client (xterm.js in `TerminalViewport.tsx`):
//! - live output is fed byte-exact and the terminal's own query answers
//!   (DA, DSR, OSC 10/11/4 colour queries, text-area size) are returned by
//!   [`Terminal::take_replies`] for the caller to `write` back, as xterm's
//!   `onData` does;
//! - snapshots and restarts replace the screen with the replay-safe history
//!   ([`Terminal::replace_with_history`]), and nothing is answered while
//!   replaying;
//! - OSC 52 clipboard access is off;
//! - bold text in the 8 base colours draws bright
//!   (`drawBoldTextInBrightColors`).
//!
//! Mode 2031 (theme change notifications), OSC 10/11 before attach and DA1
//! fallbacks are answered by the server (`theme-response.js`), not here.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Osc52, Term, TermDamage, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{Color, CursorShape as VteCursorShape, NamedColor, Processor};

/// Scrollback kept by the model (lines). The server keeps 512 KiB of
/// history for replay; this is what the view can scroll.
pub const SCROLLBACK_LINES: usize = 10_000;

/// A straight (non-premultiplied) sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 0xff }
    }

    /// `0xRRGGBB`, opaque.
    pub const fn hex(value: u32) -> Self {
        Self::rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    fn from_vte(rgb: alacritty_terminal::vte::ansi::Rgb) -> Self {
        Self::rgb(rgb.r, rgb.g, rgb.b)
    }

    fn to_vte(self) -> alacritty_terminal::vte::ansi::Rgb {
        alacritty_terminal::vte::ansi::Rgb {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }
}

/// Colours the view fills from theme tokens. The defaults are a neutral
/// dark palette for tests and headless use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalPalette {
    /// ANSI 0–15 (normal then bright).
    pub ansi: [Rgba; 16],
    pub foreground: Rgba,
    pub background: Rgba,
    pub cursor: Rgba,
    /// Text drawn under a block cursor; `None` uses `background`.
    pub cursor_text: Option<Rgba>,
    pub selection_background: Rgba,
    /// `None` keeps each cell's own foreground.
    pub selection_foreground: Option<Rgba>,
    /// Alpha applied to `DIM` (SGR 2) foregrounds; xterm.js uses 50%.
    pub dim_alpha: u8,
}

impl Default for TerminalPalette {
    fn default() -> Self {
        Self {
            ansi: [
                Rgba::hex(0x000000),
                Rgba::hex(0xcd3131),
                Rgba::hex(0x0dbc79),
                Rgba::hex(0xe5e510),
                Rgba::hex(0x2472c8),
                Rgba::hex(0xbc3fbc),
                Rgba::hex(0x11a8cd),
                Rgba::hex(0xe5e5e5),
                Rgba::hex(0x666666),
                Rgba::hex(0xf14c4c),
                Rgba::hex(0x23d18b),
                Rgba::hex(0xf5f543),
                Rgba::hex(0x3b8eea),
                Rgba::hex(0xd670d6),
                Rgba::hex(0x29b8db),
                Rgba::hex(0xffffff),
            ],
            foreground: Rgba::hex(0xcccccc),
            background: Rgba::hex(0x1e1e1e),
            cursor: Rgba::hex(0xffffff),
            cursor_text: None,
            selection_background: Rgba::hex(0x264f78),
            selection_foreground: None,
            dim_alpha: 0x80,
        }
    }
}

/// xterm's 256-colour table entry for 16..=255.
fn xterm_256(index: u8) -> Rgba {
    if index >= 232 {
        let level = 8 + 10 * (index - 232);
        return Rgba::rgb(level, level, level);
    }
    let i = index - 16;
    let step = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
    Rgba::rgb(step(i / 36), step((i / 6) % 6), step(i % 6))
}

/// Per-cell attributes in a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CellFlags(pub u16);

impl CellFlags {
    pub const BOLD: Self = Self(1);
    pub const ITALIC: Self = Self(1 << 1);
    /// Any underline style (single, double, curly, dotted, dashed).
    pub const UNDERLINE: Self = Self(1 << 2);
    /// SGR 7. `fg`/`bg` are already swapped.
    pub const INVERSE: Self = Self(1 << 3);
    /// SGR 2. `fg` already carries the palette's `dim_alpha`.
    pub const DIM: Self = Self(1 << 4);
    pub const STRIKETHROUGH: Self = Self(1 << 5);
    /// SGR 8. `fg` already equals `bg`.
    pub const HIDDEN: Self = Self(1 << 6);
    /// First half of a double-width character; draw it over two cells.
    pub const WIDE: Self = Self(1 << 7);
    /// Second half of a wide character: draw nothing (background only).
    pub const WIDE_SPACER: Self = Self(1 << 8);
    /// Padding at the end of a line before a wide char that wrapped.
    pub const LEADING_WIDE_SPACER: Self = Self(1 << 9);
    /// Inside the selection; colours already reflect it.
    pub const SELECTED: Self = Self(1 << 10);
    /// `bg` is the palette background, so the view can skip filling it.
    pub const DEFAULT_BG: Self = Self(1 << 11);
    pub const DOUBLE_UNDERLINE: Self = Self(1 << 12);
    pub const UNDERCURL: Self = Self(1 << 13);
    /// Part of an OSC 8 hyperlink.
    pub const HYPERLINK: Self = Self(1 << 14);

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl std::ops::BitOr for CellFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// One cell, colours resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotCell {
    pub c: char,
    /// Combining marks drawn on top of `c`.
    pub zerowidth: Option<Box<[char]>>,
    pub fg: Rgba,
    pub bg: Rgba,
    pub flags: CellFlags,
}

/// One visible row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLine {
    pub cells: Vec<SnapshotCell>,
    /// The line soft-wraps into the next one.
    pub wrapped: bool,
}

impl SnapshotLine {
    /// The row's text: spacers dropped, combining marks kept, trailing
    /// blanks trimmed.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.cells.len());
        for cell in &self.cells {
            if cell.flags.contains(CellFlags::WIDE_SPACER)
                || cell.flags.contains(CellFlags::LEADING_WIDE_SPACER)
            {
                continue;
            }
            out.push(cell.c);
            if let Some(marks) = &cell.zerowidth {
                out.extend(marks.iter());
            }
        }
        out.truncate(out.trim_end().len());
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    /// Outline block (unfocused).
    HollowBlock,
    Underline,
    Beam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotCursor {
    /// Viewport row (0 = top).
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    /// The cursor sits on a wide character (draw it two cells wide).
    pub wide: bool,
    pub color: Rgba,
    pub text_color: Rgba,
}

/// Which rows changed since the previous [`Terminal::snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Damage {
    /// Repaint everything (first snapshot, resize, scroll, palette or
    /// selection change, alternate screen switch...).
    Full,
    /// Viewport rows that changed, ascending. Empty = nothing changed.
    Lines(Vec<usize>),
}

impl Damage {
    pub fn is_line_damaged(&self, row: usize) -> bool {
        match self {
            Self::Full => true,
            Self::Lines(lines) => lines.binary_search(&row).is_ok(),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Lines(l) if l.is_empty())
    }
}

/// Modes the view needs for input encoding and painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalModes {
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    /// Any mouse reporting mode (click, drag or motion).
    pub mouse_reporting: bool,
    pub mouse_motion: bool,
    pub mouse_drag: bool,
    pub sgr_mouse: bool,
    pub utf8_mouse: bool,
    pub focus_reporting: bool,
    pub alternate_scroll: bool,
    pub show_cursor: bool,
}

impl TerminalModes {
    fn from_term(mode: TermMode) -> Self {
        Self {
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse_reporting: mode.intersects(TermMode::MOUSE_MODE),
            mouse_motion: mode.contains(TermMode::MOUSE_MOTION),
            mouse_drag: mode.contains(TermMode::MOUSE_DRAG),
            sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
            utf8_mouse: mode.contains(TermMode::UTF8_MOUSE),
            focus_reporting: mode.contains(TermMode::FOCUS_IN_OUT),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            show_cursor: mode.contains(TermMode::SHOW_CURSOR),
        }
    }
}

/// What the view paints. Lines are `Arc`s: an unchanged line is the same
/// allocation as in the previous snapshot.
#[derive(Debug, Clone)]
pub struct GridSnapshot {
    pub cols: usize,
    pub rows: usize,
    /// `rows` entries, top to bottom.
    pub lines: Vec<Arc<SnapshotLine>>,
    pub cursor: Option<SnapshotCursor>,
    pub damage: Damage,
    /// Lines scrolled back from the bottom (0 = following output).
    pub display_offset: usize,
    /// Scrollback lines available above the screen.
    pub history_size: usize,
    pub modes: TerminalModes,
    pub background: Rgba,
}

impl GridSnapshot {
    /// All visible rows as text (see [`SnapshotLine::text`]).
    pub fn text(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.text()).collect()
    }
}

/// Kind of selection gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Character-wise drag.
    Simple,
    /// Rectangular (alt-drag).
    Block,
    /// Double click: word-wise.
    Semantic,
    /// Triple click: line-wise.
    Lines,
}

/// Which half of a cell a pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellSide {
    Left,
    Right,
}

#[derive(Default)]
struct Sink {
    events: Vec<Event>,
}

/// Collects `Term` events; drained after every feed.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Sink>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .events
            .push(event);
    }
}

#[derive(Debug, Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn term_config() -> Config {
    Config {
        scrolling_history: SCROLLBACK_LINES,
        osc52: Osc52::Disabled,
        ..Config::default()
    }
}

/// One terminal screen.
pub struct Terminal {
    term: Term<Listener>,
    parser: Processor,
    listener: Listener,
    palette: TerminalPalette,
    size: Size,
    cell_width: u16,
    cell_height: u16,
    replies: Vec<String>,
    title: Option<String>,
    bells: u32,
    lines: Vec<Arc<SnapshotLine>>,
    /// The next snapshot must be full (palette or selection changed).
    force_full: bool,
    last_selection: Option<SelectionRange>,
    last_display_offset: usize,
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("cols", &self.size.cols)
            .field("rows", &self.size.rows)
            .finish_non_exhaustive()
    }
}

impl Terminal {
    /// A blank `cols`×`rows` screen (each clamped to at least 1).
    pub fn new(cols: usize, rows: usize, palette: TerminalPalette) -> Self {
        let size = Size {
            cols: cols.max(1),
            rows: rows.max(1),
        };
        let listener = Listener::default();
        Self {
            term: Term::new(term_config(), &size, listener.clone()),
            parser: Processor::new(),
            listener,
            palette,
            size,
            cell_width: 0,
            cell_height: 0,
            replies: Vec::new(),
            title: None,
            bells: 0,
            lines: Vec::new(),
            force_full: true,
            last_selection: None,
            last_display_offset: 0,
        }
    }

    pub fn cols(&self) -> usize {
        self.size.cols
    }

    pub fn rows(&self) -> usize {
        self.size.rows
    }

    /// Feed live output. Query answers are queued for [`Self::take_replies`].
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.process_events(true);
    }

    /// Feed bytes without answering queries (history replay).
    pub fn feed_replay(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.process_events(false);
    }

    /// Reset to a blank screen (same size and palette) and replay
    /// `history`: a `snapshot` or `restarted` message.
    pub fn replace_with_history(&mut self, history: &str) {
        self.term = Term::new(term_config(), &self.size, self.listener.clone());
        self.parser = Processor::new();
        self.listener
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .events
            .clear();
        self.title = None;
        self.force_full = true;
        self.feed_replay(history.as_bytes());
        // A replay never leaves a synchronized update open.
        if self.parser.sync_timeout().sync_timeout().is_some() {
            self.parser.stop_sync(&mut self.term);
            self.process_events(false);
        }
    }

    /// Answers the terminal produced for the remote program (DA, DSR,
    /// colour queries...). Send each with `write`.
    pub fn take_replies(&mut self) -> Vec<String> {
        std::mem::take(&mut self.replies)
    }

    /// OSC 0/2 title, if the program set one.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// BEL count since the last call.
    pub fn take_bells(&mut self) -> u32 {
        std::mem::take(&mut self.bells)
    }

    /// When a synchronized update (`?2026`) is holding output, the instant
    /// it times out; call [`Self::tick`] then.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Flush an expired synchronized update. Returns whether it did.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.sync_deadline() {
            Some(deadline) if deadline <= now => {
                self.parser.stop_sync(&mut self.term);
                self.process_events(true);
                true
            }
            _ => false,
        }
    }

    /// Resize the grid (reflowing the primary screen) and remember the
    /// cell size for text-area-size queries. Returns whether the
    /// cols/rows changed, i.e. the server PTY needs a resize too.
    pub fn resize(&mut self, cols: usize, rows: usize, cell_width: u16, cell_height: u16) -> bool {
        self.cell_width = cell_width;
        self.cell_height = cell_height;
        let size = Size {
            cols: cols.max(1),
            rows: rows.max(1),
        };
        if size.cols == self.size.cols && size.rows == self.size.rows {
            return false;
        }
        self.size = size;
        self.term.resize(size);
        self.force_full = true;
        true
    }

    pub fn palette(&self) -> &TerminalPalette {
        &self.palette
    }

    pub fn set_palette(&mut self, palette: TerminalPalette) {
        if palette != self.palette {
            self.palette = palette;
            self.force_full = true;
        }
    }

    /// Scroll the viewport by `lines` (positive = up into history).
    pub fn scroll_display(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_page_up(&mut self) {
        self.term.scroll_display(Scroll::PageUp);
    }

    pub fn scroll_page_down(&mut self) {
        self.term.scroll_display(Scroll::PageDown);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn scroll_to_top(&mut self) {
        self.term.scroll_display(Scroll::Top);
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn modes(&self) -> TerminalModes {
        TerminalModes::from_term(*self.term.mode())
    }

    /// Set focus (a focused block cursor is solid, else hollow).
    pub fn set_focused(&mut self, focused: bool) {
        if self.term.is_focused != focused {
            self.term.is_focused = focused;
            self.force_full = true;
        }
    }

    fn point(&self, col: usize, row: usize) -> Point {
        let col = col.min(self.size.cols - 1);
        let row = row.min(self.size.rows - 1);
        viewport_to_point(self.display_offset(), Point::new(row, Column(col)))
    }

    /// Start a selection at a viewport cell.
    pub fn start_selection(&mut self, kind: SelectionKind, col: usize, row: usize, side: CellSide) {
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Block => SelectionType::Block,
            SelectionKind::Semantic => SelectionType::Semantic,
            SelectionKind::Lines => SelectionType::Lines,
        };
        let point = self.point(col, row);
        self.term.selection = Some(Selection::new(ty, point, side.into()));
    }

    /// Extend the current selection to a viewport cell.
    pub fn update_selection(&mut self, col: usize, row: usize, side: CellSide) {
        let point = self.point(col, row);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side.into());
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The selected text, for copy.
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// Select everything (screen and scrollback).
    pub fn select_all(&mut self) {
        let top = self.term.grid().topmost_line();
        let bottom = self.term.grid().bottommost_line();
        let last = self.term.grid().last_column();
        let mut selection = Selection::new(
            SelectionType::Simple,
            Point::new(top, Column(0)),
            Side::Left,
        );
        selection.update(Point::new(bottom, last), Side::Right);
        self.term.selection = Some(selection);
    }

    fn process_events(&mut self, answer: bool) {
        let events = std::mem::take(
            &mut self
                .listener
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .events,
        );
        for event in events {
            match event {
                Event::PtyWrite(text) if answer => self.replies.push(text),
                Event::ColorRequest(index, format) if answer => {
                    let color = self.query_color(index);
                    self.replies.push(format(color.to_vte()));
                }
                Event::TextAreaSizeRequest(format) if answer => {
                    let size = WindowSize {
                        num_lines: self.size.rows as u16,
                        num_cols: self.size.cols as u16,
                        cell_width: self.cell_width,
                        cell_height: self.cell_height,
                    };
                    self.replies.push(format(size));
                }
                Event::Title(title) => self.title = Some(title),
                Event::ResetTitle => self.title = None,
                Event::Bell if answer => self.bells = self.bells.saturating_add(1),
                _ => {}
            }
        }
    }

    /// The colour a query for palette slot `index` reports.
    fn query_color(&self, index: usize) -> Rgba {
        if let Some(rgb) = self.term.colors()[index] {
            return Rgba::from_vte(rgb);
        }
        match index {
            0..=15 => self.palette.ansi[index],
            16..=255 => xterm_256(index as u8),
            i if i == NamedColor::Foreground as usize => self.palette.foreground,
            i if i == NamedColor::Background as usize => self.palette.background,
            i if i == NamedColor::Cursor as usize => self.palette.cursor,
            _ => self.palette.foreground,
        }
    }

    fn resolve(&self, color: Color, bold: bool) -> Rgba {
        let colors = self.term.colors();
        match color {
            Color::Spec(rgb) => Rgba::from_vte(rgb),
            Color::Indexed(i) => {
                let i = if bold && i < 8 { i + 8 } else { i };
                colors[i as usize].map_or_else(
                    || {
                        if i < 16 {
                            self.palette.ansi[i as usize]
                        } else {
                            xterm_256(i)
                        }
                    },
                    Rgba::from_vte,
                )
            }
            Color::Named(named) => {
                let named = if bold && (named as usize) < 8 {
                    named.to_bright()
                } else {
                    named
                };
                if let Some(rgb) = colors[named] {
                    return Rgba::from_vte(rgb);
                }
                let n = named as usize;
                match named {
                    _ if n < 16 => self.palette.ansi[n],
                    NamedColor::Foreground | NamedColor::BrightForeground => {
                        self.palette.foreground
                    }
                    NamedColor::Background => self.palette.background,
                    NamedColor::Cursor => self.palette.cursor,
                    NamedColor::DimForeground => {
                        self.palette.foreground.with_alpha(self.palette.dim_alpha)
                    }
                    // Dim{Black..White}: the base colour; DIM alpha is applied by flag.
                    other => {
                        let base = other as usize - NamedColor::DimBlack as usize;
                        self.palette.ansi[base.min(7)]
                    }
                }
            }
        }
    }

    fn is_default_bg(&self, color: Color) -> bool {
        matches!(color, Color::Named(NamedColor::Background))
            && self.term.colors()[NamedColor::Background].is_none()
    }

    fn default_background(&self) -> Rgba {
        self.term.colors()[NamedColor::Background].map_or(self.palette.background, Rgba::from_vte)
    }

    fn snapshot_cell(&self, cell: &Cell, selected: bool) -> SnapshotCell {
        let f = cell.flags;
        let bold = f.contains(Flags::BOLD);
        let mut fg = self.resolve(cell.fg, bold);
        let mut bg = self.resolve(cell.bg, false);
        let mut flags = CellFlags::empty();
        let mut default_bg = self.is_default_bg(cell.bg);
        let pairs = [
            (Flags::BOLD, CellFlags::BOLD),
            (Flags::ITALIC, CellFlags::ITALIC),
            (Flags::INVERSE, CellFlags::INVERSE),
            (Flags::DIM, CellFlags::DIM),
            (Flags::STRIKEOUT, CellFlags::STRIKETHROUGH),
            (Flags::HIDDEN, CellFlags::HIDDEN),
            (Flags::WIDE_CHAR, CellFlags::WIDE),
            (Flags::WIDE_CHAR_SPACER, CellFlags::WIDE_SPACER),
            (
                Flags::LEADING_WIDE_CHAR_SPACER,
                CellFlags::LEADING_WIDE_SPACER,
            ),
            (Flags::DOUBLE_UNDERLINE, CellFlags::DOUBLE_UNDERLINE),
            (Flags::UNDERCURL, CellFlags::UNDERCURL),
        ];
        for (from, to) in pairs {
            if f.contains(from) {
                flags.insert(to);
            }
        }
        if f.intersects(Flags::ALL_UNDERLINES) {
            flags.insert(CellFlags::UNDERLINE);
        }
        if cell.hyperlink().is_some() {
            flags.insert(CellFlags::HYPERLINK);
        }
        if f.contains(Flags::DIM) {
            fg = fg.with_alpha(self.palette.dim_alpha);
        }
        if f.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            fg.a = 0xff;
            default_bg = false;
        }
        if f.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if selected {
            flags.insert(CellFlags::SELECTED);
            bg = self.palette.selection_background;
            if let Some(sel_fg) = self.palette.selection_foreground {
                fg = sel_fg;
            }
            default_bg = false;
        }
        if default_bg {
            flags.insert(CellFlags::DEFAULT_BG);
        }
        SnapshotCell {
            c: cell.c,
            zerowidth: cell.zerowidth().map(Box::from),
            fg,
            bg,
            flags,
        }
    }

    fn build_line(&self, row: usize, selection: Option<&SelectionRange>) -> SnapshotLine {
        let line = Line(row as i32) - self.display_offset();
        let grid_row = &self.term.grid()[line];
        let cols = self.size.cols;
        let mut cells = Vec::with_capacity(cols);
        for col in 0..cols {
            let cell = &grid_row[Column(col)];
            let point = Point::new(line, Column(col));
            let selected = selection.is_some_and(|s| s.contains(point));
            cells.push(self.snapshot_cell(cell, selected));
        }
        let wrapped = grid_row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        SnapshotLine { cells, wrapped }
    }

    /// Build the visible grid and report what changed since the previous
    /// call. Unchanged lines are reused, so this is cheap when little moved.
    pub fn snapshot(&mut self) -> GridSnapshot {
        let rows = self.size.rows;
        let display_offset = self.display_offset();
        let selection = self
            .term
            .selection
            .as_ref()
            .and_then(|s| s.to_range(&self.term));

        let mut full = self.force_full
            || self.lines.len() != rows
            || selection != self.last_selection
            || display_offset != self.last_display_offset;
        let mut damaged = Vec::new();
        match self.term.damage() {
            TermDamage::Full => full = true,
            TermDamage::Partial(lines) => {
                if !full {
                    damaged.extend(lines.map(|d| d.line).filter(|&l| l < rows));
                }
            }
        }
        self.term.reset_damage();
        self.force_full = false;
        self.last_selection = selection;
        self.last_display_offset = display_offset;

        let damage = if full {
            self.lines = (0..rows)
                .map(|row| Arc::new(self.build_line(row, selection.as_ref())))
                .collect();
            Damage::Full
        } else {
            damaged.sort_unstable();
            damaged.dedup();
            // alacritty reports a line as damaged when the cursor merely
            // passed over it; keep only lines whose content differs.
            let mut changed = Vec::with_capacity(damaged.len());
            for row in damaged {
                let line = self.build_line(row, selection.as_ref());
                if *self.lines[row] != line {
                    self.lines[row] = Arc::new(line);
                    changed.push(row);
                }
            }
            Damage::Lines(changed)
        };

        GridSnapshot {
            cols: self.size.cols,
            rows,
            lines: self.lines.clone(),
            cursor: self.cursor(display_offset),
            damage,
            display_offset,
            history_size: self.term.grid().history_size(),
            modes: self.modes(),
            background: self.default_background(),
        }
    }

    fn cursor(&self, display_offset: usize) -> Option<SnapshotCursor> {
        let content = self.term.renderable_content();
        let cursor = content.cursor;
        let shape = match cursor.shape {
            VteCursorShape::Hidden => return None,
            VteCursorShape::Block if !self.term.is_focused => CursorShape::HollowBlock,
            VteCursorShape::Block => CursorShape::Block,
            VteCursorShape::HollowBlock => CursorShape::HollowBlock,
            VteCursorShape::Underline => CursorShape::Underline,
            VteCursorShape::Beam => CursorShape::Beam,
        };
        let row = cursor.point.line.0 + display_offset as i32;
        if row < 0 || row as usize >= self.size.rows {
            return None;
        }
        let wide = self.term.grid()[cursor.point]
            .flags
            .contains(Flags::WIDE_CHAR);
        let color =
            self.term.colors()[NamedColor::Cursor].map_or(self.palette.cursor, Rgba::from_vte);
        Some(SnapshotCursor {
            row: row as usize,
            col: cursor.point.column.0,
            shape,
            wide,
            color,
            text_color: self.palette.cursor_text.unwrap_or(self.palette.background),
        })
    }
}

impl From<CellSide> for Side {
    fn from(side: CellSide) -> Self {
        match side {
            CellSide::Left => Side::Left,
            CellSide::Right => Side::Right,
        }
    }
}
