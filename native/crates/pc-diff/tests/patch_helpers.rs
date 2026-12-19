//! Ports of the web UI's diff unit tests:
//! `packages/ui/src/lib/diff/patchFileDiff.test.ts` and
//! `packages/ui/src/components/views/diff/diffFormatters.test.ts`.

use pc_diff::patch::{complete_patch_contents, with_patch_header};
use pc_diff::{
    ChangeKind, extract_hunk_patch, file_diff_from_patch, is_binary_patch, parse_patch,
    split_patch_into_hunks, trim_patch_context,
};

const SAMPLE_PATCH: &str = "diff --git a/foo.txt b/foo.txt
index 1111111..2222222 100644
--- a/foo.txt
+++ b/foo.txt
@@ -1,4 +1,5 @@
 line1
+added-top
 line2
 line3
 line4
@@ -10,3 +11,4 @@
 line10
-deleted-mid
 line11
+added-bottom
";

// splitPatchIntoHunks

#[test]
fn splits_a_multi_hunk_patch_into_standalone_per_hunk_patches() {
    let hunks = split_patch_into_hunks(SAMPLE_PATCH);
    assert_eq!(hunks.len(), 2);
    assert!(hunks[0].contains("diff --git a/foo.txt b/foo.txt"));
    assert!(hunks[0].contains("--- a/foo.txt"));
    assert!(hunks[0].contains("+++ b/foo.txt"));
    assert!(hunks[0].contains("@@ -1,4 +1,5 @@"));
    assert!(hunks[0].contains("+added-top"));
    assert!(!hunks[0].contains("@@ -10,3 +11,4 @@"));
    assert!(!hunks[0].contains("added-bottom"));
    assert!(hunks[1].contains("@@ -10,3 +11,4 @@"));
    assert!(hunks[1].contains("-deleted-mid"));
    assert!(hunks[1].contains("+added-bottom"));
    assert!(!hunks[1].contains("added-top"));
}

#[test]
fn each_hunk_keeps_the_file_header_so_it_applies_on_its_own() {
    for hunk in split_patch_into_hunks(SAMPLE_PATCH) {
        assert!(hunk.starts_with("diff --git a/foo.txt b/foo.txt\n"));
        assert!(hunk.lines().any(|l| l == "--- a/foo.txt"));
        assert!(hunk.lines().any(|l| l == "+++ b/foo.txt"));
        assert!(hunk.lines().any(|l| l.starts_with("@@ ")));
    }
}

#[test]
fn returns_empty_for_an_empty_patch_or_a_patch_without_hunks() {
    assert!(split_patch_into_hunks("").is_empty());
    assert!(split_patch_into_hunks("diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n").is_empty());
}

#[test]
fn handles_a_single_hunk_patch() {
    let single = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,1 +1,2 @@\n a\n+b\n";
    let hunks = split_patch_into_hunks(single);
    assert_eq!(hunks.len(), 1);
    assert!(hunks[0].contains("+b"));
}

// extractHunkPatch

#[test]
fn extract_returns_the_standalone_patch_for_the_requested_index() {
    let second = extract_hunk_patch(SAMPLE_PATCH, 1).expect("second hunk");
    assert!(second.contains("@@ -10,3 +11,4 @@"));
    assert!(second.contains("diff --git a/foo.txt b/foo.txt"));
}

#[test]
fn extract_returns_none_for_out_of_range_indices() {
    // The TS test also covers -1 and 1.5, which `usize` rules out.
    assert!(extract_hunk_patch(SAMPLE_PATCH, 2).is_none());
    assert!(extract_hunk_patch("", 0).is_none());
}

// diffFormatters

#[test]
fn detects_binary_diff_patch_header() {
    assert!(is_binary_patch(
        "Binary files a/img.png and b/img.png differ"
    ));
    assert!(is_binary_patch("GIT binary patch\nliteral 0\n..."));
    assert!(!is_binary_patch(
        "--- a/file.txt\n+++ b/file.txt\n@@ -1 +1 @@\n-a\n+b"
    ));
}

#[test]
fn creates_binary_diff_data_for_binary_patches() {
    let patch = "diff --git a/img.png b/img.png\nindex 1..2 100644\nBinary files a/img.png and b/img.png differ\n";
    let files = parse_patch(patch);
    assert_eq!(files.len(), 1);
    assert!(files[0].binary);
    assert!(files[0].hunks.is_empty());
    // A bare binary line (no `diff --git`) has no file header; the UI checks
    // `is_binary_patch` first, as the web UI does.
    assert!(is_binary_patch(
        "Binary files a/img.png and b/img.png differ"
    ));
}

#[test]
fn creates_text_diff_data_for_textual_patches() {
    let patch = "--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n";
    let f = file_diff_from_patch("file.txt", patch, 3);
    assert!(!f.binary);
    assert_eq!(f.hunks.len(), 1);
    assert_eq!(f.stats().additions, 1);
    assert_eq!(f.stats().deletions, 1);
}

// fileDiffFromPatch and its helpers (no TS tests; behaviour from the source)

#[test]
fn full_context_patch_becomes_expandable_with_trimmed_context() {
    let mut patch =
        String::from("diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,30 +1,30 @@\n");
    for i in 1..=30 {
        if i == 15 {
            patch.push_str("-old15\n+new15\n");
        } else {
            patch.push_str(&format!(" l{i}\n"));
        }
    }
    let (before, after) = complete_patch_contents(&patch).expect("full context");
    assert_eq!(before.lines().count(), 30);
    assert!(after.contains("new15\n"));
    let f = file_diff_from_patch("f.txt", &patch, 3);
    assert!(!f.is_partial);
    assert_eq!(f.hunks.len(), 1);
    let h = &f.hunks[0];
    assert_eq!(
        (h.old_start, h.old_count, h.new_start, h.new_count),
        (12, 7, 12, 7)
    );
    assert_eq!(h.collapsed_before, 11);
    assert_eq!(f.trailing_range_size(), 12);
    assert_eq!(f.old_lines.len(), 30);
}

#[test]
fn partial_patch_stays_partial_and_gets_a_header_when_bare() {
    let f = file_diff_from_patch("x.rs", "@@ -5,2 +5,2 @@\n a\n-b\n+c\n", 3);
    assert!(f.is_partial);
    assert_eq!(&*f.name, "x.rs");
    assert!(with_patch_header("x.rs", "@@ -1 +1 @@\n-a\n+b\n").starts_with("Index: x.rs\n"));
    assert_eq!(with_patch_header("x", "  \n"), "  \n");
}

#[test]
fn full_context_detection_needs_one_hunk_from_line_one() {
    let two = "diff --git a/a b/a\n@@ -1,1 +1,1 @@\n-a\n+b\n@@ -9,1 +9,1 @@\n-c\n+d\n";
    assert!(complete_patch_contents(two).is_none());
    let late = "diff --git a/a b/a\n@@ -4,1 +4,1 @@\n-a\n+b\n";
    assert!(complete_patch_contents(late).is_none());
    let no_eol = "diff --git a/a b/a\n@@ -1,1 +1,1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n";
    assert_eq!(
        complete_patch_contents(no_eol),
        Some(("a".to_string(), "b".to_string()))
    );
    let new_file = "diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1,2 @@\n+x\n+y\n";
    let f = file_diff_from_patch("n", new_file, 3);
    assert_eq!(f.change, ChangeKind::Added);
    assert!(!f.is_partial);
    assert!(f.old_lines.is_empty());
    assert_eq!(f.new_lines.len(), 2);
}

#[test]
fn trim_patch_context_splits_long_unchanged_runs() {
    let mut patch = String::from("@@ -1,40 +1,40 @@\n");
    for i in 1..=40 {
        match i {
            5 => patch.push_str("-a\n+b\n"),
            35 => patch.push_str("-c\n+d\n"),
            _ => patch.push_str(&format!(" {i}\n")),
        }
    }
    let out = trim_patch_context(&patch, 3);
    let headers: Vec<&str> = out.lines().filter(|l| l.starts_with("@@")).collect();
    assert_eq!(headers, ["@@ -2,7 +2,7 @@", "@@ -32,7 +32,7 @@"]);
    assert!(out.ends_with('\n'));
    let f = &parse_patch(&out)[0];
    assert_eq!(f.hunks.len(), 2);
    assert_eq!(f.hunks[1].collapsed_before, 31 - 8);
}
