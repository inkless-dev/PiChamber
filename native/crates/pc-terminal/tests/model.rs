//! Feeding recorded-style byte streams and checking snapshots.

use std::sync::Arc;

use pc_terminal::{
    CellFlags, CellSide, CursorShape, Damage, Rgba, SelectionKind, Terminal, TerminalPalette,
};

fn term(cols: usize, rows: usize) -> Terminal {
    let mut t = Terminal::new(cols, rows, TerminalPalette::default());
    t.set_focused(true);
    t
}

fn text(t: &mut Terminal) -> Vec<String> {
    t.snapshot().text()
}

#[test]
fn plain_text_and_crlf() {
    let mut t = term(20, 4);
    t.feed(b"hello\r\nworld");
    let snap = t.snapshot();
    assert_eq!(snap.text(), vec!["hello", "world", "", ""]);
    let cursor = snap.cursor.expect("cursor");
    assert_eq!(
        (cursor.row, cursor.col, cursor.shape),
        (1, 5, CursorShape::Block)
    );
    assert_eq!(snap.damage, Damage::Full);
    // A bare LF keeps the column (no implicit CR).
    t.feed(b"\nX");
    assert_eq!(text(&mut t)[2], "     X");
}

#[test]
fn sgr_colours_resolve_through_palette() {
    let palette = TerminalPalette::default();
    let mut t = term(20, 2);
    t.feed(b"\x1b[31mR\x1b[1;32mG\x1b[0m\x1b[38;2;1;2;3mT\x1b[48;5;196mB\x1b[0mD");
    let snap = t.snapshot();
    let cells = &snap.lines[0].cells;
    assert_eq!(cells[0].fg, palette.ansi[1]);
    // Bold + base colour draws bright (xterm.js drawBoldTextInBrightColors).
    assert_eq!(cells[1].fg, palette.ansi[10]);
    assert!(cells[1].flags.contains(CellFlags::BOLD));
    assert_eq!(cells[2].fg, Rgba::rgb(1, 2, 3));
    assert_eq!(cells[3].bg, Rgba::rgb(255, 0, 0));
    assert!(!cells[3].flags.contains(CellFlags::DEFAULT_BG));
    assert_eq!(cells[4].fg, palette.foreground);
    assert_eq!(cells[4].bg, palette.background);
    assert!(cells[4].flags.contains(CellFlags::DEFAULT_BG));
    assert_eq!(snap.background, palette.background);
}

#[test]
fn attribute_flags() {
    let palette = TerminalPalette::default();
    let mut t = term(20, 2);
    t.feed(b"\x1b[3mi\x1b[0m\x1b[4mu\x1b[0m\x1b[7mv\x1b[0m\x1b[2md\x1b[0m\x1b[9ms\x1b[0m\x1b[8mh\x1b[0m\x1b[4:3mc");
    let snap = t.snapshot();
    let c = &snap.lines[0].cells;
    assert!(c[0].flags.contains(CellFlags::ITALIC));
    assert!(c[1].flags.contains(CellFlags::UNDERLINE));
    assert!(c[2].flags.contains(CellFlags::INVERSE));
    assert_eq!((c[2].fg, c[2].bg), (palette.background, palette.foreground));
    assert!(c[3].flags.contains(CellFlags::DIM));
    assert_eq!(c[3].fg, palette.foreground.with_alpha(palette.dim_alpha));
    assert!(c[4].flags.contains(CellFlags::STRIKETHROUGH));
    assert!(c[5].flags.contains(CellFlags::HIDDEN));
    assert_eq!(c[5].fg, c[5].bg);
    assert!(c[6].flags.contains(CellFlags::UNDERCURL));
    assert!(c[6].flags.contains(CellFlags::UNDERLINE));
}

#[test]
fn cursor_movement_and_erase() {
    let mut t = term(10, 5);
    t.feed(b"\x1b[3;5HX\x1b[1;1Habcdef\x1b[1;3H\x1b[K");
    let snap = t.snapshot();
    assert_eq!(snap.text()[0], "ab");
    assert_eq!(snap.text()[2], "    X");
    let cursor = snap.cursor.unwrap();
    assert_eq!((cursor.row, cursor.col), (0, 2));
    // Hidden cursor (DECTCEM off) and a beam (DECSCUSR 5).
    t.feed(b"\x1b[?25l");
    assert!(t.snapshot().cursor.is_none());
    t.feed(b"\x1b[?25h\x1b[5 q");
    assert_eq!(t.snapshot().cursor.unwrap().shape, CursorShape::Beam);
    t.set_focused(false);
    t.feed(b"\x1b[2 q");
    assert_eq!(t.snapshot().cursor.unwrap().shape, CursorShape::HollowBlock);
}

#[test]
fn alternate_screen_round_trip() {
    let mut t = term(20, 3);
    t.feed(b"main screen");
    t.feed(b"\x1b[?1049h\x1b[H\x1b[2Jalt");
    let snap = t.snapshot();
    assert!(snap.modes.alt_screen);
    assert_eq!(snap.text(), vec!["alt", "", ""]);
    t.feed(b"\x1b[?1049l");
    let snap = t.snapshot();
    assert!(!snap.modes.alt_screen);
    assert_eq!(snap.text()[0], "main screen");
}

#[test]
fn wide_and_combining_characters() {
    let mut t = term(10, 2);
    t.feed("a中b e\u{301}".as_bytes());
    let snap = t.snapshot();
    let c = &snap.lines[0].cells;
    assert_eq!(c[1].c, '中');
    assert!(c[1].flags.contains(CellFlags::WIDE));
    assert!(c[2].flags.contains(CellFlags::WIDE_SPACER));
    assert_eq!(c[3].c, 'b');
    assert_eq!(c[5].zerowidth.as_deref(), Some(&['\u{301}'][..]));
    assert_eq!(snap.text()[0], "a中b e\u{301}");
    // A wide char that does not fit wraps, leaving a leading spacer.
    let mut t = term(4, 2);
    t.feed("abc中".as_bytes());
    let snap = t.snapshot();
    assert!(
        snap.lines[0].cells[3]
            .flags
            .contains(CellFlags::LEADING_WIDE_SPACER)
    );
    assert!(snap.lines[0].wrapped);
    assert_eq!(snap.text(), vec!["abc", "中"]);
}

#[test]
fn resize_reflows_primary_screen() {
    let mut t = term(10, 4);
    t.feed(b"0123456789abcde");
    assert_eq!(text(&mut t)[..2], ["0123456789", "abcde"]);
    assert!(t.resize(20, 4, 8, 16));
    let snap = t.snapshot();
    assert_eq!(snap.damage, Damage::Full);
    assert_eq!(snap.text()[0], "0123456789abcde");
    assert_eq!((snap.cols, snap.rows), (20, 4));
    assert!(!t.resize(20, 4, 8, 16));
    // Shrinking wraps again; rows that no longer fit above the cursor go
    // to scrollback.
    assert!(t.resize(5, 4, 8, 16));
    assert_eq!(text(&mut t)[0], "abcde");
    t.scroll_display(2);
    assert_eq!(text(&mut t)[..3], ["01234", "56789", "abcde"]);
}

#[test]
fn damage_tracks_changed_lines_only() {
    let mut t = term(10, 4);
    t.feed(b"one\r\ntwo");
    assert_eq!(t.snapshot().damage, Damage::Full);
    let first = t.snapshot();
    assert!(first.damage.is_empty());
    t.feed(b"\r\n\r\nfour");
    let snap = t.snapshot();
    assert_eq!(snap.damage, Damage::Lines(vec![3]));
    assert!(Arc::ptr_eq(&snap.lines[0], &first.lines[0]));
    assert!(!snap.damage.is_line_damaged(0));
    // Cursor movement alone changes no content.
    t.feed(b"\x1b[H");
    assert!(t.snapshot().damage.is_empty());
    t.set_palette(TerminalPalette {
        foreground: Rgba::hex(0x123456),
        ..TerminalPalette::default()
    });
    assert_eq!(t.snapshot().damage, Damage::Full);
}

#[test]
fn query_replies_are_returned_for_live_output_only() {
    let mut t = term(10, 3);
    t.feed(b"\x1b[6n\x1b]11;?\x07\x1b[c");
    let replies = t.take_replies();
    assert_eq!(replies[0], "\x1b[1;1R");
    assert_eq!(replies[1], "\x1b]11;rgb:1e1e/1e1e/1e1e\x07");
    assert!(replies[2].starts_with("\x1b[?"), "{:?}", replies[2]);
    assert!(t.take_replies().is_empty());

    t.feed_replay(b"\x1b[6n\x1b]10;?\x1b\\");
    assert!(t.take_replies().is_empty());

    // An OSC 11 set is reported back by a later query.
    t.feed(b"\x1b]11;rgb:01/02/03\x07\x1b]11;?\x07");
    assert_eq!(t.take_replies(), vec!["\x1b]11;rgb:0101/0202/0303\x07"]);
    assert_eq!(t.snapshot().background, Rgba::rgb(1, 2, 3));
}

#[test]
fn title_and_bell() {
    let mut t = term(10, 2);
    t.feed(b"\x1b]0;my title\x07\x07");
    assert_eq!(t.title(), Some("my title"));
    assert_eq!(t.take_bells(), 1);
    t.feed_replay(b"\x07");
    assert_eq!(t.take_bells(), 0);
}

#[test]
fn snapshot_replay_replaces_screen() {
    let mut t = term(20, 3);
    t.feed(b"old content\x1b[?1049h");
    t.replace_with_history("$ echo hi\r\nhi\r\n$ ");
    let snap = t.snapshot();
    assert_eq!(snap.text(), vec!["$ echo hi", "hi", "$"]);
    assert!(!snap.modes.alt_screen);
    assert_eq!(snap.damage, Damage::Full);
    // An unterminated synchronized update in history does not hold output.
    t.replace_with_history("\x1b[?2026hpartial");
    assert!(t.sync_deadline().is_none());
    assert_eq!(text(&mut t)[0], "partial");
}

#[test]
fn synchronized_update_holds_until_end() {
    let mut t = term(20, 2);
    t.feed(b"\x1b[?2026hframe");
    assert!(t.sync_deadline().is_some());
    assert_eq!(text(&mut t)[0], "");
    t.feed(b"\x1b[?2026l");
    assert_eq!(text(&mut t)[0], "frame");
    t.feed(b"\x1b[?2026hlate");
    let deadline = t.sync_deadline().unwrap();
    assert!(t.tick(deadline));
    assert_eq!(text(&mut t)[0], "framelate");
}

#[test]
fn scrollback_and_viewport() {
    let mut t = term(10, 3);
    for i in 0..10 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    let snap = t.snapshot();
    assert_eq!(snap.text(), vec!["line8", "line9", ""]);
    assert_eq!(snap.history_size, 8);
    t.scroll_display(2);
    let snap = t.snapshot();
    assert_eq!(snap.display_offset, 2);
    assert_eq!(snap.damage, Damage::Full);
    assert_eq!(snap.text(), vec!["line6", "line7", "line8"]);
    // The cursor row is below the viewport while scrolled back.
    assert!(snap.cursor.is_none());
    t.scroll_to_bottom();
    assert_eq!(t.snapshot().display_offset, 0);
}

#[test]
fn selection_text_and_flags() {
    let palette = TerminalPalette::default();
    let mut t = term(20, 3);
    t.feed(b"hello world\r\nsecond");
    t.start_selection(SelectionKind::Simple, 0, 0, CellSide::Left);
    t.update_selection(4, 0, CellSide::Right);
    assert_eq!(t.selection_text().as_deref(), Some("hello"));
    let snap = t.snapshot();
    assert_eq!(snap.damage, Damage::Full);
    let c = &snap.lines[0].cells;
    assert!(c[0].flags.contains(CellFlags::SELECTED));
    assert_eq!(c[0].bg, palette.selection_background);
    assert!(!c[5].flags.contains(CellFlags::SELECTED));

    t.start_selection(SelectionKind::Semantic, 8, 0, CellSide::Left);
    assert_eq!(t.selection_text().as_deref(), Some("world"));
    t.start_selection(SelectionKind::Lines, 0, 1, CellSide::Left);
    assert_eq!(t.selection_text().as_deref(), Some("second\n"));
    t.select_all();
    assert_eq!(t.selection_text().as_deref(), Some("hello world\nsecond\n"));
    t.clear_selection();
    assert!(!t.has_selection());
}

#[test]
fn modes_for_input_encoding() {
    let mut t = term(10, 2);
    t.feed(b"\x1b[?1h\x1b[?2004h\x1b[?1000h\x1b[?1006h\x1b[?1004h");
    let m = t.snapshot().modes;
    assert!(m.app_cursor && m.bracketed_paste && m.mouse_reporting && m.sgr_mouse);
    assert!(m.focus_reporting);
}

#[test]
fn osc52_clipboard_is_ignored() {
    let mut t = term(10, 2);
    t.feed(b"\x1b]52;c;?\x07\x1b]52;c;aGk=\x07");
    assert!(t.take_replies().is_empty());
}
