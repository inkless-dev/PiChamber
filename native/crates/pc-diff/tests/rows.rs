use pc_diff::{
    BuildOptions, DiffRows, DiffStyle, ExpandButtons, ExpandDirection, FileDiff, LineKind, RowKind,
    RowMetrics, Side, ViewState, parse_patch,
};

/// A 50-line file with lines 10 and 40 changed, full contents attached.
fn full_file() -> FileDiff {
    let old: String = (1..=50).map(|i| format!("l{i}\n")).collect();
    let new: String = (1..=50)
        .map(|i| match i {
            10 | 40 => format!("L{i}\n"),
            _ => format!("l{i}\n"),
        })
        .collect();
    let patch = "diff --git a/f.txt b/f.txt
--- a/f.txt
+++ b/f.txt
@@ -7,7 +7,7 @@
 l7
 l8
 l9
-l10
+L10
 l11
 l12
 l13
@@ -37,7 +37,7 @@
 l37
 l38
 l39
-l40
+L40
 l41
 l42
 l43
";
    parse_patch(patch).remove(0).with_contents(&old, &new)
}

fn opts(style: DiffStyle) -> BuildOptions {
    BuildOptions {
        style,
        ..BuildOptions::default()
    }
}

fn describe(rows: &DiffRows) -> Vec<String> {
    rows.rows
        .iter()
        .map(|r| match &r.kind {
            RowKind::FileHeader => "H".to_string(),
            RowKind::Separator(s) => format!("S{}:{}/{}", s.gap, s.hidden, s.range),
            RowKind::Unified(u) => {
                let k = match u.cell.kind {
                    LineKind::Context => ' ',
                    LineKind::ContextExpanded => '~',
                    LineKind::Deletion => '-',
                    LineKind::Addition => '+',
                };
                format!("{k}{}", u.cell.text)
            }
            RowKind::Split(s) => format!(
                "{}|{}",
                s.old.as_ref().map_or("", |c| c.text.as_str()),
                s.new.as_ref().map_or("", |c| c.text.as_str())
            ),
            RowKind::NoNewline { old, new } => format!("EOF{}{}", *old as u8, *new as u8),
            RowKind::Binary => "BIN".into(),
            RowKind::LargeDiff { changed } => format!("LARGE{changed}"),
        })
        .collect()
}

#[test]
fn unified_rows_with_collapsed_gaps() {
    let f = full_file();
    assert_eq!(f.hunks[0].collapsed_before, 6);
    assert_eq!(f.hunks[1].collapsed_before, 23);
    assert_eq!(f.trailing_range_size(), 7);
    // Pierre's counts: every line of the new file plus the deletions.
    assert_eq!(f.unified_line_count_expanded(), 52);
    assert_eq!(f.split_line_count_expanded(), 50);

    let rows = DiffRows::build(
        std::slice::from_ref(&f),
        &ViewState::default(),
        &opts(DiffStyle::Unified),
    );
    let d = describe(&rows);
    assert_eq!(
        d,
        [
            "H", "S0:6/6", " l7", " l8", " l9", "-l10", "+L10", " l11", " l12", " l13", "S1:23/23",
            " l37", " l38", " l39", "-l40", "+L40", " l41", " l42", " l43", "S2:7/7"
        ]
    );
    // Separator buttons follow Pierre's `createSeparator`.
    let buttons = |i: usize| match &rows.rows[i].kind {
        RowKind::Separator(s) => s.buttons,
        _ => panic!("not a separator"),
    };
    let b = |up, down, both, all| {
        Some(ExpandButtons {
            up,
            down,
            both,
            all,
        })
    };
    assert_eq!(buttons(1), b(false, true, false, false));
    assert_eq!(buttons(10), b(true, true, false, true));
    assert_eq!(buttons(19), b(true, false, false, false));
    match &rows.rows[1].kind {
        RowKind::Separator(s) => assert_eq!(s.label(), "6 unmodified lines"),
        _ => unreachable!(),
    }
    // Context rows carry both numbers; changes carry their side's number.
    match &rows.rows[5].kind {
        RowKind::Unified(u) => {
            assert_eq!((u.old_number(), u.new_number()), (Some(10), None));
            assert_eq!(u.cell.pair, Some(9));
        }
        _ => unreachable!(),
    }
    match &rows.rows[2].kind {
        RowKind::Unified(u) => assert_eq!((u.old_number(), u.new_number()), (Some(7), Some(7))),
        _ => unreachable!(),
    }
}

#[test]
fn split_rows_pair_deletions_with_additions() {
    let patch = "--- a/x\n+++ b/x\n@@ -1,5 +1,3 @@\n a\n-b\n-c\n-d\n+B\n e\n";
    let files = parse_patch(patch);
    let rows = DiffRows::build(&files, &ViewState::default(), &opts(DiffStyle::Split));
    assert_eq!(describe(&rows), ["H", "a|a", "b|B", "c|", "d|", "e|e"]);
    let RowKind::Split(s) = &rows.rows[2].kind else {
        panic!()
    };
    assert_eq!(s.old.as_ref().unwrap().pair, Some(1));
    assert_eq!(s.new.as_ref().unwrap().pair, Some(1));
    let RowKind::Split(s) = &rows.rows[3].kind else {
        panic!()
    };
    assert_eq!(s.old.as_ref().unwrap().pair, None);
    assert_eq!(s.old.as_ref().unwrap().number, 3);

    let rows = DiffRows::build(&files, &ViewState::default(), &opts(DiffStyle::Unified));
    assert_eq!(describe(&rows), ["H", " a", "-b", "-c", "-d", "+B", " e"]);
    assert_eq!(files[0].unified_line_count(), 6);
    assert_eq!(files[0].split_line_count(), 5);
}

#[test]
fn more_additions_than_deletions_leave_old_side_empty() {
    let files = parse_patch("--- a/x\n+++ b/x\n@@ -1,1 +1,3 @@\n-a\n+A\n+B\n+C\n");
    let rows = DiffRows::build(&files, &ViewState::default(), &opts(DiffStyle::Split));
    assert_eq!(describe(&rows), ["H", "a|A", "|B", "|C"]);
}

#[test]
fn expansion_reveals_lines_and_updates_separators() {
    let f = full_file();
    let files = std::slice::from_ref(&f);
    let mut state = ViewState::default();
    let o = opts(DiffStyle::Unified);

    state.expand(f.id, 1, ExpandDirection::Up, 20);
    let rows = DiffRows::build(files, &state, &o);
    let d = describe(&rows);
    let sep = d.iter().position(|s| s.starts_with("S1")).unwrap();
    assert_eq!(d[sep], "S1:3/23");
    assert_eq!(&d[sep - 20..sep][..2], ["~l14", "~l15"]);
    assert_eq!(d[sep - 1], "~l33");
    assert_eq!(d[sep + 1], " l37");
    let RowKind::Unified(u) = &rows.rows[sep - 20].kind else {
        panic!()
    };
    assert_eq!((u.old_number(), u.new_number()), (Some(14), Some(14)));

    // Down 20 more covers the gap: no separator left.
    state.expand(f.id, 1, ExpandDirection::Down, 20);
    let d = describe(&DiffRows::build(files, &state, &o));
    assert!(!d.iter().any(|s| s.starts_with("S1")));
    assert_eq!(d.iter().filter(|s| s.starts_with('~')).count(), 23);

    // The first gap expands downward; the trailing gap upward.
    state.expand(f.id, 0, ExpandDirection::Down, 4);
    state.expand(f.id, 2, ExpandDirection::Up, 5);
    let d = describe(&DiffRows::build(files, &state, &o));
    assert_eq!(&d[..7], ["H", "S0:2/6", "~l3", "~l4", "~l5", "~l6", " l7"]);
    assert_eq!(&d[d.len() - 3..], ["~l47", "~l48", "S2:2/7"]);

    // Expand all on a gap, then everything.
    state.expand_gap_fully(f.id, 2);
    let d = describe(&DiffRows::build(files, &state, &o));
    assert_eq!(d.last().unwrap(), "~l50");
    state.file_mut(f.id).expand_all = true;
    let rows = DiffRows::build(files, &state, &o);
    assert_eq!(rows.len(), 1 + 52);
    let rows = DiffRows::build(files, &state, &opts(DiffStyle::Split));
    assert_eq!(rows.len(), 1 + 50);
}

#[test]
fn threshold_renders_small_gaps_inline() {
    let f = full_file();
    let o = BuildOptions {
        collapsed_context_threshold: 6,
        ..opts(DiffStyle::Unified)
    };
    let d = describe(&DiffRows::build(
        std::slice::from_ref(&f),
        &ViewState::default(),
        &o,
    ));
    assert_eq!(&d[..3], ["H", "~l1", "~l2"]);
    assert!(d.iter().any(|s| s == "S1:23/23"));
}

#[test]
fn partial_diffs_show_gaps_without_buttons_or_trailing_gap() {
    let files =
        parse_patch("--- a/x\n+++ b/x\n@@ -5,2 +5,2 @@\n a\n-b\n+c\n@@ -20,1 +20,1 @@\n-y\n+z\n");
    let rows = DiffRows::build(&files, &ViewState::default(), &opts(DiffStyle::Unified));
    let d = describe(&rows);
    assert_eq!(d, ["H", "S0:4/4", " a", "-b", "+c", "S1:13/13", "-y", "+z"]);
    let RowKind::Separator(s) = &rows.rows[1].kind else {
        panic!()
    };
    assert_eq!(s.buttons, None);
    // Expansion requests on a partial diff change nothing.
    let mut state = ViewState::default();
    state.expand(files[0].id, 0, ExpandDirection::Both, 20);
    assert_eq!(
        describe(&DiffRows::build(&files, &state, &opts(DiffStyle::Unified))),
        d
    );
}

#[test]
fn no_newline_rows() {
    let files = parse_patch(
        "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n-b\n\\ No newline at end of file\n+a\n+c\n\\ No newline at end of file\n",
    );
    let d = describe(&DiffRows::build(
        &files,
        &ViewState::default(),
        &opts(DiffStyle::Unified),
    ));
    assert_eq!(d, ["H", "-a", "-b", "EOF10", "+a", "+c", "EOF01"]);
    let d = describe(&DiffRows::build(
        &files,
        &ViewState::default(),
        &opts(DiffStyle::Split),
    ));
    assert_eq!(d, ["H", "a|a", "b|c", "EOF11"]);

    let files = parse_patch(
        "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+b\n c\n\\ No newline at end of file\n",
    );
    let d = describe(&DiffRows::build(
        &files,
        &ViewState::default(),
        &opts(DiffStyle::Unified),
    ));
    assert_eq!(d, ["H", "-a", "+b", " c", "EOF11"]);
}

#[test]
fn placeholders_and_collapsed_files() {
    let mut patch =
        String::from("diff --git a/big b/big\n--- a/big\n+++ b/big\n@@ -0,0 +1,501 @@\n");
    for i in 0..501 {
        patch.push_str(&format!("+{i}\n"));
    }
    patch.push_str("diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\n");
    let files = parse_patch(&patch);
    let mut state = ViewState::default();
    let o = opts(DiffStyle::Unified);
    assert_eq!(
        describe(&DiffRows::build(&files, &state, &o)),
        ["H", "LARGE501", "H", "BIN"]
    );
    state.file_mut(files[0].id).render_large = true;
    assert_eq!(DiffRows::build(&files, &state, &o).len(), 1 + 501 + 2);
    state.toggle_collapsed(files[0].id);
    state.toggle_collapsed(files[1].id);
    assert_eq!(describe(&DiffRows::build(&files, &state, &o)), ["H", "H"]);
}

#[test]
fn keys_are_unique_and_stable_across_expansion() {
    let f = full_file();
    let files = std::slice::from_ref(&f);
    for style in [DiffStyle::Unified, DiffStyle::Split] {
        let mut state = ViewState::default();
        let before = DiffRows::build(files, &state, &opts(style));
        state.expand(f.id, 1, ExpandDirection::Both, 5);
        let after = DiffRows::build(files, &state, &opts(style));
        let mut seen = std::collections::HashSet::new();
        assert!(after.rows.iter().all(|r| seen.insert(r.key)));
        for (i, r) in before.rows.iter().enumerate() {
            if matches!(r.kind, RowKind::Separator(_)) {
                continue;
            }
            let j = after.find(&r.key).expect("row survives");
            assert_eq!(after.rows[j].kind, r.kind, "row {i}");
        }
    }
}

#[test]
fn offsets_and_sticky_headers() {
    let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,3 +1,3 @@\n x\n-y\n+z\n w\n\
                 diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-p\n+q\n";
    let files = parse_patch(patch);
    let m = RowMetrics::default();
    let rows = DiffRows::build(&files, &ViewState::default(), &BuildOptions::default());
    // H(1.5) x -y +z w | H(1.5) -p +q
    assert_eq!(rows.header_rows(), [0, 5]);
    assert_eq!(rows.offset_of(1), 1.5);
    assert_eq!(rows.offset_of(5), 5.5);
    assert_eq!(rows.total_height(), 5.5 + 1.5 + 2.0);
    assert_eq!(rows.row_at_offset(0.0), 0);
    assert_eq!(rows.row_at_offset(1.49), 0);
    assert_eq!(rows.row_at_offset(1.5), 1);
    assert_eq!(rows.row_at_offset(100.0), rows.len() - 1);
    assert_eq!(rows.visible_range(1.6, 3.0), 1..3);
    assert_eq!(rows.sticky_header_at(4), Some(0));
    assert_eq!(rows.sticky_header_at(5), Some(5));
    assert_eq!(rows.sticky_header_at(8), Some(5));

    let s = rows.sticky_header_at_offset(1.0).unwrap();
    assert_eq!((s.row, s.offset), (0, 0.0));
    // Next header at 5.5: at y = 4.5 it is 1.0 below the top, so the sticky one moves up 0.5.
    let s = rows.sticky_header_at_offset(4.5).unwrap();
    assert_eq!((s.row, s.offset), (0, -0.5));
    let s = rows.sticky_header_at_offset(6.0).unwrap();
    assert_eq!((s.row, s.offset), (5, 0.0));
    assert_eq!(rows.rows[0].height(&m), 1.5);

    let empty = DiffRows::build(&[], &ViewState::default(), &BuildOptions::default());
    assert!(empty.is_empty());
    assert_eq!(empty.sticky_header_at_offset(0.0), None);
}

#[test]
fn rows_without_headers_and_cheap_clones() {
    let files = parse_patch("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n");
    let o = BuildOptions {
        file_headers: false,
        ..BuildOptions::default()
    };
    let rows = DiffRows::build(&files, &ViewState::default(), &o);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.sticky_header_at(1), None);
    let RowKind::Unified(u) = &rows.rows[0].kind else {
        panic!()
    };
    assert_eq!(u.cell.side, Side::Old);
    // Line text shares the parsed buffer.
    let c = rows.rows[0].clone();
    let RowKind::Unified(u2) = &c.kind else {
        panic!()
    };
    assert_eq!(u2.cell.text.as_ptr(), u.cell.text.as_ptr());
}
