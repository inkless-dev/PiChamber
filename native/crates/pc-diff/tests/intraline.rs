use pc_diff::intraline::MAX_LINE_DIFF_LENGTH;
use pc_diff::{
    BuildOptions, DiffRows, DiffStyle, IntralineCache, LineDiffType, RowKind, Side, ViewState,
    line_ranges, parse_patch,
};

fn ranges(old: &str, new: &str, ty: LineDiffType) -> (Vec<&'static str>, Vec<String>) {
    let r = line_ranges(old, new, ty, MAX_LINE_DIFF_LENGTH).expect("ranges");
    let o = r
        .old
        .iter()
        .map(|x| &*Box::leak(old[x.clone()].to_string().into_boxed_str()))
        .collect();
    let n = r.new.iter().map(|x| new[x.clone()].to_string()).collect();
    (o, n)
}

#[test]
fn word_alt_marks_changed_words() {
    let (o, n) = ranges(
        "const value = 1;",
        "const total = 2;",
        LineDiffType::WordAlt,
    );
    assert_eq!(o, ["value", "1"]);
    assert_eq!(n, ["total", "2"]);
}

#[test]
fn word_alt_joins_across_single_character_gaps() {
    let (o, n) = ranges("foo bar baz", "FOO BAR baz", LineDiffType::WordAlt);
    assert_eq!(o, ["foo bar"]);
    assert_eq!(n, ["FOO BAR"]);
    // Plain word mode keeps them apart.
    let (o, _) = ranges("foo bar baz", "FOO BAR baz", LineDiffType::Word);
    assert_eq!(o, ["foo", "bar"]);
}

#[test]
fn char_mode_and_unicode_words() {
    let (o, n) = ranges("abc", "abd", LineDiffType::Char);
    assert_eq!((o, n), (vec!["c"], vec!["d".to_string()]));
    let (o, n) = ranges("le café noir", "le cafe noir", LineDiffType::WordAlt);
    assert_eq!(o, ["café"]);
    assert_eq!(n, ["cafe"]);
}

#[test]
fn pure_insertions_and_identical_lines() {
    let (o, n) = ranges("call(a)", "call(a, b)", LineDiffType::WordAlt);
    assert!(o.is_empty());
    assert_eq!(n.concat(), ", b");
    let (o, n) = ranges("same", "same", LineDiffType::WordAlt);
    assert!(o.is_empty() && n.is_empty());
}

/// Expected values captured from jsdiff 9.0.0 (the version `@pierre/diffs` uses) with Pierre's
/// `pushOrJoinSpan`, via node.
#[test]
fn parity_with_jsdiff() {
    type Case = (
        &'static str,
        &'static str,
        LineDiffType,
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: &[Case] = &[
        (
            "const value = 1;",
            "const total = 2;",
            LineDiffType::Word,
            &["value", "1"],
            &["total", "2"],
        ),
        (
            "const value = 1;",
            "const total = 2;",
            LineDiffType::Char,
            &["v", "ue", "1"],
            &["tot", "2"],
        ),
        (
            "foo bar baz",
            "FOO BAR baz",
            LineDiffType::Char,
            &["foo", "bar"],
            &["FOO", "BAR"],
        ),
        (
            "le café noir",
            "le cafe noir",
            LineDiffType::Char,
            &["é"],
            &["e"],
        ),
        (
            "le café noir",
            "le cafe noir",
            LineDiffType::Word,
            &["café"],
            &["cafe"],
        ),
        (
            "call(a)",
            "call(a, b)",
            LineDiffType::WordAlt,
            &[],
            &[", b"],
        ),
        (
            "let a = 1;",
            "let b = 1;",
            LineDiffType::WordAlt,
            &["a"],
            &["b"],
        ),
    ];
    for &(old, new, ty, eo, en) in cases {
        let (o, n) = ranges(old, new, ty);
        assert_eq!(o, eo, "{old:?} -> {new:?} {ty:?} old");
        assert_eq!(n, en, "{old:?} -> {new:?} {ty:?} new");
    }
}

#[test]
fn disabled_and_too_long() {
    assert!(line_ranges("a", "b", LineDiffType::None, 1000).is_none());
    let long = "x".repeat(1001);
    assert!(line_ranges(&long, "y", LineDiffType::WordAlt, 1000).is_none());
    assert!(line_ranges("a", "b", LineDiffType::WordAlt, 0).is_none());
}

#[test]
fn cache_uses_row_pairs() {
    let files = parse_patch("--- a/x\n+++ b/x\n@@ -1,2 +1,1 @@\n-let a = 1;\n-gone\n+let b = 1;\n");
    let rows = DiffRows::build(
        &files,
        &ViewState::default(),
        &BuildOptions {
            style: DiffStyle::Split,
            ..BuildOptions::default()
        },
    );
    let mut cache = IntralineCache::new();
    let RowKind::Split(s) = &rows.rows[1].kind else {
        panic!()
    };
    let old = s.old.as_ref().unwrap();
    let new = s.new.as_ref().unwrap();
    let r = cache.get(&files[0], old, LineDiffType::WordAlt).unwrap();
    assert_eq!(&old.text[r.old[0].clone()], "a");
    let r2 = cache.get(&files[0], new, LineDiffType::WordAlt).unwrap();
    assert!(std::sync::Arc::ptr_eq(&r, &r2));
    assert_eq!(&new.text[r2.new[0].clone()], "b");
    assert_eq!(new.side, Side::New);
    // The unpaired deletion has no ranges.
    let RowKind::Split(s) = &rows.rows[2].kind else {
        panic!()
    };
    assert!(
        cache
            .get(&files[0], s.old.as_ref().unwrap(), LineDiffType::WordAlt)
            .is_none()
    );
    assert!(cache.get(&files[0], old, LineDiffType::None).is_none());
}
