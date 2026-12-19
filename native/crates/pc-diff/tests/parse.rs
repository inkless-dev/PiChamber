use pc_diff::{ChangeKind, DiffStats, Group, parse_patch};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture")
}

#[test]
fn real_fixture_from_the_dev_server() {
    // `GET /api/git/diff?source=head&context=3` for each changed file of the demo repo,
    // concatenated.
    let files = parse_patch(&fixture("pcdemo-head.patch"));
    let names: Vec<&str> = files.iter().map(|f| &*f.name).collect();
    assert_eq!(names, ["billing.ts", "retry.ts", "settings.ts"]);

    let billing = &files[0];
    assert_eq!(billing.change, ChangeKind::Modified);
    assert_eq!(billing.hunks.len(), 2);
    assert_eq!(billing.old_oid.as_deref(), Some("f5ba6c3"));
    assert_eq!(billing.mode.as_deref(), Some("100644"));
    assert_eq!(
        billing.hunks[1].context.as_ref().map(|t| t.as_str()),
        Some("export function total(invoices: Invoice[]): number {")
    );
    assert_eq!(billing.hunks[0].collapsed_before, 0);
    // Hunk 1 covers new lines 1-7; hunk 2 starts at 9.
    assert_eq!(billing.hunks[1].collapsed_before, 1);

    let retry = &files[1];
    assert_eq!(retry.change, ChangeKind::Added);
    assert_eq!(retry.stats().additions, 3);
    assert!(retry.old_lines.is_empty());

    let total = DiffStats::total(&files);
    assert_eq!(
        (total.files, total.additions, total.deletions),
        (3, 2 + 3 + 2, 1 + 2)
    );
    assert!(files.iter().all(|f| f.is_partial));
}

#[test]
fn fixture_lines_keep_text_without_prefixes() {
    let f = &parse_patch(&fixture("settings.patch"))[0];
    let h = &f.hunks[0];
    assert_eq!(
        h.groups,
        [
            Group::Context {
                len: 1,
                old_index: 0,
                new_index: 0
            },
            Group::Change {
                deletions: 1,
                additions: 1,
                old_index: 1,
                new_index: 1
            },
            Group::Context {
                len: 1,
                old_index: 2,
                new_index: 2
            },
            Group::Change {
                deletions: 1,
                additions: 1,
                old_index: 3,
                new_index: 3
            },
            Group::Context {
                len: 3,
                old_index: 4,
                new_index: 4
            },
        ]
    );
    assert_eq!(f.old_lines[1], "  theme: 'light',");
    assert_eq!(f.new_lines[1], "  theme: 'system',");
    assert_eq!(f.new_lines[5], "");
}

#[test]
fn renames_copies_and_modes() {
    let patch = "diff --git a/old.rs b/new.rs
similarity index 100%
rename from old.rs
rename to new.rs
diff --git a/a.rs b/b.rs
similarity index 80%
rename from a.rs
rename to b.rs
index 111..222 100644
--- a/a.rs
+++ b/b.rs
@@ -1 +1 @@
-x
+y
diff --git a/src.txt b/dst.txt
similarity index 100%
copy from src.txt
copy to dst.txt
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
index abc..000
--- a/gone.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-a
-b
";
    let f = parse_patch(patch);
    assert_eq!(f.len(), 5);
    assert_eq!(f[0].change, ChangeKind::RenamedPure);
    assert_eq!(f[0].prev_name.as_deref(), Some("old.rs"));
    assert_eq!(&*f[0].name, "new.rs");
    assert!(f[0].hunks.is_empty());
    assert_eq!(f[1].change, ChangeKind::RenamedChanged);
    assert_eq!(f[1].prev_name.as_deref(), Some("a.rs"));
    assert_eq!(f[1].old_name(), "a.rs");
    assert_eq!(f[2].change, ChangeKind::CopiedPure);
    assert_eq!(f[2].prev_name.as_deref(), Some("src.txt"));
    assert_eq!(f[3].change, ChangeKind::Modified);
    assert!(f[3].mode_changed());
    assert_eq!(f[3].prev_mode.as_deref(), Some("100644"));
    assert_eq!(f[3].mode.as_deref(), Some("100755"));
    assert_eq!(f[3].prev_name, None);
    assert_eq!(f[4].change, ChangeKind::Deleted);
    assert_eq!(&*f[4].name, "gone.txt");
    assert_eq!(f[4].hunks[0].new_count, 0);
}

#[test]
fn binary_files() {
    let patch = "diff --git a/img.png b/img.png
index 1..2 100644
Binary files a/img.png and b/img.png differ
diff --git a/blob.bin b/blob.bin
new file mode 100644
index 0000000..e69de29
GIT binary patch
literal 4
LcmZQzWMT#Y01f~L

literal 0
HcmV?d00001

diff --git a/t.txt b/t.txt
--- a/t.txt
+++ b/t.txt
@@ -1 +1 @@
-a
+b
";
    let f = parse_patch(patch);
    assert_eq!(f.len(), 3);
    assert!(f[0].binary && f[1].binary && !f[2].binary);
    assert_eq!(f[1].change, ChangeKind::Added);
    assert_eq!(f[2].stats().changed_lines(), 2);
}

#[test]
fn no_newline_at_end_of_file() {
    let both = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n-b\n\\ No newline at end of file\n+a\n+c\n\\ No newline at end of file\n";
    let h = &parse_patch(both)[0].hunks[0];
    assert!(h.no_eof_newline_old && h.no_eof_newline_new);

    let old_only = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n";
    let h = &parse_patch(old_only)[0].hunks[0];
    assert!(h.no_eof_newline_old && !h.no_eof_newline_new);

    let context = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+b\n c\n\\ No newline at end of file\n";
    let h = &parse_patch(context)[0].hunks[0];
    assert!(h.no_eof_newline_old && h.no_eof_newline_new);
}

#[test]
fn crlf_patches_and_crlf_content() {
    let patch = "diff --git a/w.txt b/w.txt\r\n--- a/w.txt\r\n+++ b/w.txt\r\n@@ -1,2 +1,2 @@\r\n a\r\n-b\r\n+c\r\n";
    let f = &parse_patch(patch)[0];
    assert_eq!(&*f.name, "w.txt");
    assert!(f.crlf);
    assert_eq!(f.old_lines[1], "b");
    assert_eq!(f.new_lines[1], "c");
    assert_eq!(f.hunks[0].header, "@@ -1,2 +1,2 @@");
}

#[test]
fn plain_unified_multi_file_and_dev_null() {
    let patch = "Only in a: z
--- a/one.txt\t2024-01-01 00:00:00
+++ b/one.txt\t2024-01-02 00:00:00
@@ -1,2 +1,2 @@
--- not a header, a removed line
+++ not a header, an added line
 tail
--- /dev/null
+++ two.txt
@@ -0,0 +1 @@
+new
";
    let f = parse_patch(patch);
    assert_eq!(f.len(), 2);
    // Matching `a/` / `b/` prefixes are stripped (Pierre would report a rename).
    assert_eq!(&*f[0].name, "one.txt");
    assert_eq!(f[0].change, ChangeKind::Modified);
    assert_eq!(f[0].old_lines[0], "-- not a header, a removed line");
    assert_eq!(f[0].new_lines[0], "++ not a header, an added line");
    assert_eq!(&*f[1].name, "two.txt");
    assert_eq!(f[1].change, ChangeKind::Added);
}

#[test]
fn quoted_and_spaced_paths() {
    let patch = "diff --git \"a/caf\\303\\251 x.txt\" \"b/caf\\303\\251 x.txt\"
--- \"a/caf\\303\\251 x.txt\"
+++ \"b/caf\\303\\251 x.txt\"
@@ -1 +1 @@
-a
+b
diff --git a/my file.txt b/my file.txt
old mode 100644
new mode 100755
";
    let f = parse_patch(patch);
    assert_eq!(&*f[0].name, "café x.txt");
    assert_eq!(&*f[1].name, "my file.txt");
}

#[test]
fn bare_hunks_truncated_hunks_and_junk_lines() {
    // A bare hunk still parses (unnamed file).
    let f = parse_patch("@@ -3,2 +3,2 @@ fn x()\n a\n-b\n+c\n");
    assert_eq!(f.len(), 1);
    assert_eq!(&*f[0].name, "");
    assert_eq!(f[0].hunks[0].context.as_ref().unwrap(), "fn x()");

    // A hunk that claims more lines than it has ends at the next hunk.
    let f =
        &parse_patch("--- a/x\n+++ b/x\n@@ -1,5 +1,5 @@\n a\n-b\n+c\n@@ -20,1 +20,1 @@\n-y\n+z\n")
            [0];
    assert_eq!(f.hunks.len(), 2);
    assert_eq!(f.hunks[1].deletions, 1);

    // An empty line inside a hunk is a context line with its space stripped; junk is skipped.
    let f = &parse_patch("--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n\n?junk\n-b\n+c\n")[0];
    assert_eq!(f.old_lines.len(), 3);
    assert_eq!(f.old_lines[1], "");

    // format-patch trailers after the last hunk are ignored.
    let f = &parse_patch(
        "From 1234567890abcdef Mon Sep 17 00:00:00 2001\nSubject: x\n---\n x | 2 +-\n\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n-- \n2.40.0\n",
    )[0];
    assert_eq!(f.stats().changed_lines(), 2);
    assert_eq!(f.old_lines.len(), 1);
}

#[test]
fn ids_are_stable_and_distinct() {
    let p = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
    let a = parse_patch(p);
    let b = parse_patch(&format!("{p}{p}"));
    assert_eq!(a[0].id, b[0].id);
    assert_ne!(b[0].id, b[1].id);
}

#[test]
fn empty_and_headerless_input() {
    assert!(parse_patch("").is_empty());
    assert!(parse_patch("hello\nworld\n").is_empty());
}
