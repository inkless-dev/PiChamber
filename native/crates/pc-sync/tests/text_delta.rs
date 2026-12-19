//! Port of `packages/ui/src/lib/pi/text-delta.test.ts`.

use pc_sync::{Merge, apply_assistant_text_delta as apply, merge_delta};

#[test]
fn appends_incremental_suffixes() {
    assert_eq!(apply("Hello, ", "world!"), "Hello, world!");
}

#[test]
fn replaces_with_a_cumulative_snapshot_instead_of_concatenating_it() {
    assert_eq!(apply("Let", "Let me look"), "Let me look");
    assert_eq!(
        apply("Let me look", "Let me look at the tests"),
        "Let me look at the tests"
    );
}

#[test]
fn ignores_a_stale_shorter_snapshot() {
    assert_eq!(
        apply("Let me look at the tests", "Let me look"),
        "Let me look at the tests"
    );
}

#[test]
fn merges_overlapping_window_chunks_instead_of_stuttering() {
    assert_eq!(
        apply(
            "Let me look at the tests",
            " me look at the tests and documentation"
        ),
        "Let me look at the tests and documentation"
    );
}

#[test]
fn keeps_identical_chunks_as_a_no_op() {
    assert_eq!(apply("KhulaPolicy", "KhulaPolicy"), "KhulaPolicy");
}

// Rust-only edge cases.

#[test]
fn empty_inputs() {
    assert_eq!(apply("", "abc"), "abc");
    assert_eq!(apply("abc", ""), "abc");
    assert_eq!(merge_delta("abc", ""), Merge::Unchanged);
}

#[test]
fn every_merge_is_an_append() {
    for (current, delta) in [
        ("ab", "bc"),
        ("abc", "abcd"),
        ("abc", "xyz"),
        ("abc", "c"),
        ("abc", "ab"),
    ] {
        let merged = apply(current, delta);
        assert!(
            merged.starts_with(current),
            "{current:?} + {delta:?} -> {merged:?}"
        );
    }
}

#[test]
fn overlap_never_cuts_a_multibyte_char() {
    // "é" is two bytes; a byte-wise overlap must not split it.
    assert_eq!(apply("café", "é au lait"), "café au lait");
    assert_eq!(apply("日本", "本語"), "日本語");
    assert_eq!(apply("😀", "😀😀"), "😀😀");
}

#[test]
fn overlap_search_is_bounded() {
    let long = "x".repeat(400);
    // The whole 400-byte delta overlaps, but only 256 bytes are searched.
    let delta = format!("{}y", "x".repeat(300));
    let merged = apply(&long, &delta);
    assert_eq!(merged, format!("{long}{}", &delta[256..]));
}
