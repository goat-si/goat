use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    DiffChange, DiffFileStatus, DiffLineKind, DiffParseConfig, DiffReadError, DiffReadStore,
    DiffScope, parse_unified_diff, syntax_hint_for_path,
};

const SAMPLE_MULTI_FILE_DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@ pub fn greet() {
 fn greet() {
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"more\");
 }
\\ No newline at end of file
diff --git a/assets/logo.png b/assets/logo.png
new file mode 100644
index 0000000..3333333
Binary files /dev/null and b/assets/logo.png differ
diff --git \"a/docs/old name.md\" \"b/docs/new name.md\"
similarity index 100%
rename from docs/old name.md
rename to docs/new name.md
";

#[test]
fn parses_multi_file_unified_diff_with_binary_and_quoted_rename() {
    let mut store = DiffReadStore::default();
    let summaries = store
        .load_unified_diff(DiffScope::WorkingTree, SAMPLE_MULTI_FILE_DIFF)
        .expect("parse sample diff");
    assert_eq!(summaries.len(), 3);

    // Same order as the patch.
    assert_eq!(summaries[0].path, "src/lib.rs");
    assert_eq!(summaries[0].status, DiffFileStatus::Modified);
    assert_eq!(summaries[0].additions, 2);
    assert_eq!(summaries[0].deletions, 1);
    assert_eq!(summaries[0].syntax_hint, "rust");

    assert_eq!(summaries[1].path, "assets/logo.png");
    assert!(summaries[1].is_binary);
    assert_eq!(summaries[1].status, DiffFileStatus::Binary);

    assert_eq!(summaries[2].path, "docs/new name.md");
    assert_eq!(summaries[2].old_path.as_deref(), Some("docs/old name.md"));
    assert_eq!(summaries[2].status, DiffFileStatus::Renamed);
    assert_eq!(summaries[2].syntax_hint, "markdown");

    let lib = store
        .file_diff(DiffScope::WorkingTree, "src/lib.rs")
        .expect("src/lib.rs diff");
    assert_eq!(lib.hunks.len(), 1);
    let hunk = &lib.hunks[0];
    assert_eq!(hunk.heading.as_deref(), Some("pub fn greet() {"));
    assert_eq!(hunk.old_start, 1);
    assert_eq!(hunk.old_count, 3);
    assert_eq!(hunk.new_start, 1);
    assert_eq!(hunk.new_count, 4);
    assert_eq!(hunk.lines.len(), 6);
    assert_eq!(hunk.lines[0].kind, DiffLineKind::Context);
    assert_eq!(hunk.lines[0].old_line, Some(1));
    assert_eq!(hunk.lines[0].new_line, Some(1));
    assert_eq!(hunk.lines[1].kind, DiffLineKind::Deletion);
    assert_eq!(hunk.lines[1].old_line, Some(2));
    assert_eq!(hunk.lines[1].new_line, None);
    assert_eq!(hunk.lines[2].kind, DiffLineKind::Addition);
    assert_eq!(hunk.lines[2].old_line, None);
    assert_eq!(hunk.lines[2].new_line, Some(2));
    assert_eq!(hunk.lines[5].kind, DiffLineKind::NoNewline);
}

#[test]
fn enforces_total_payload_budget_and_per_file_truncation() {
    let mut strict = DiffReadStore::new(DiffParseConfig {
        max_total_bytes: 32,
        ..DiffParseConfig::default()
    });
    let err = strict
        .load_unified_diff(DiffScope::Staged, SAMPLE_MULTI_FILE_DIFF)
        .expect_err("must reject oversized payload");
    assert!(matches!(
        err,
        DiffReadError::DiffTooLarge { max_bytes: 32, .. }
    ));

    // The truncating load drops hunk text past the total budget and keeps every file and count.
    let mut store = DiffReadStore::new(DiffParseConfig {
        max_total_bytes: 60,
        ..DiffParseConfig::default()
    });
    let summaries = store
        .load_unified_diff_truncated(DiffScope::Staged, SAMPLE_MULTI_FILE_DIFF)
        .expect("an oversized diff is truncated on request");
    assert_eq!(summaries.len(), 3);
    assert!(summaries[0].is_truncated);
    assert_eq!(summaries[0].additions, 2);
    assert_eq!(summaries[0].deletions, 1);
    let lib = store
        .file_diff(DiffScope::Staged, "src/lib.rs")
        .expect("lib.rs over the total budget");
    assert_eq!(
        lib.truncation_reason.as_deref(),
        Some("diff exceeded total byte budget (60 bytes)")
    );
    let retained: usize = lib
        .hunks
        .iter()
        .map(|h| h.header.len() + h.lines.iter().map(|l| l.content.len()).sum::<usize>())
        .sum();
    assert!(retained <= 60, "retained {retained} bytes");

    let mut trunc_store = DiffReadStore::new(DiffParseConfig {
        max_total_bytes: 64 * 1024,
        max_file_bytes: 64 * 1024,
        max_lines_per_file: 2,
    });
    trunc_store
        .load_unified_diff(DiffScope::WorkingTree, SAMPLE_MULTI_FILE_DIFF)
        .expect("parse with line cap");
    let lib = trunc_store
        .file_diff(DiffScope::WorkingTree, "src/lib.rs")
        .expect("lib.rs");
    assert!(lib.summary.is_truncated);
    assert!(lib.truncation_reason.is_some());
    assert_eq!(lib.hunks[0].lines.len(), 2);
    // Additions/deletions counts remain accurate even after truncation.
    assert_eq!(lib.summary.additions, 2);
    assert_eq!(lib.summary.deletions, 1);
}

#[test]
fn reviewed_flags_toggle_preserve_across_reloads_and_prune_missing_files() {
    let mut store = DiffReadStore::default();
    store
        .load_unified_diff(DiffScope::BranchBase, SAMPLE_MULTI_FILE_DIFF)
        .expect("initial load");

    assert!(
        store
            .toggle_reviewed(DiffScope::BranchBase, "src/lib.rs")
            .expect("toggle on")
    );
    assert!(
        store
            .set_reviewed(DiffScope::BranchBase, "assets/logo.png", true)
            .expect("mark binary reviewed")
    );

    let snap = store.snapshot(DiffScope::BranchBase);
    assert_eq!(snap.total_files, 3);
    assert_eq!(snap.reviewed_files, 2);

    // Reload with only src/lib.rs: src/lib.rs keeps reviewed=true, assets/logo.png is pruned.
    let smaller = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1 @@
-a
+b
";
    store
        .load_unified_diff(DiffScope::BranchBase, smaller)
        .expect("reload");
    let snap2 = store.snapshot(DiffScope::BranchBase);
    assert_eq!(snap2.total_files, 1);
    assert_eq!(snap2.reviewed_files, 1);
    assert!(snap2.files[0].reviewed);

    assert!(matches!(
        store.set_reviewed(DiffScope::BranchBase, "assets/logo.png", false),
        Err(DiffReadError::FileNotFound { .. })
    ));
}

#[test]
fn syntax_hints_cover_common_extensions_and_filenames() {
    assert_eq!(syntax_hint_for_path("crates/a/src/main.rs"), "rust");
    assert_eq!(syntax_hint_for_path("apps/ios/App.swift"), "swift");
    assert_eq!(syntax_hint_for_path("apps/android/Main.kt"), "kotlin");
    assert_eq!(syntax_hint_for_path("ui/Button.tsx"), "tsx");
    assert_eq!(syntax_hint_for_path("infra/Dockerfile"), "dockerfile");
    assert_eq!(syntax_hint_for_path("Makefile"), "makefile");
    assert_eq!(syntax_hint_for_path("README"), "text");
}

#[test]
fn pull_drain_batches_respect_byte_budget_and_monotonic_revisions() {
    let mut store = DiffReadStore::default();
    store
        .load_unified_diff(DiffScope::WorkingTree, SAMPLE_MULTI_FILE_DIFF)
        .expect("load");
    store
        .set_reviewed(DiffScope::WorkingTree, "src/lib.rs", true)
        .expect("rev 2");
    store
        .set_reviewed(DiffScope::WorkingTree, "assets/logo.png", true)
        .expect("rev 3");
    assert_eq!(store.revision(), 3);
    assert_eq!(store.pending_changes(), 3);

    // Tight budget drains one change per batch without stalling.
    let b1 = store.drain_changes(70);
    assert_eq!(b1.from_revision, 0);
    assert_eq!(b1.revision, 1);
    assert_eq!(b1.changes.len(), 1);
    assert!(matches!(b1.changes[0], DiffChange::ScopeLoaded { .. }));
    assert!(b1.has_more);

    let b2 = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(b2.from_revision, 1);
    assert_eq!(b2.revision, 3);
    assert_eq!(b2.changes.len(), 2);
    assert!(!b2.has_more);
    assert_eq!(store.pending_changes(), 0);
}

#[test]
fn decodes_git_octal_utf8_paths_and_mixed_headers() {
    let octal_and_literal = "\
diff --git \"a/caf\\303\\251.txt\" \"b/caf\\303\\251.txt\"
--- \"a/caf\\303\\251.txt\"
+++ \"b/caf\\303\\251.txt\"
@@ -1 +1 @@
-old
+new
diff --git a/303251.txt b/303251.txt
--- a/303251.txt
+++ b/303251.txt
@@ -1 +1 @@
-a
+b
diff --git a/plain.txt \"b/caf\\303\\251 renamed.txt\"
similarity index 100%
rename from plain.txt
rename to \"caf\\303\\251 renamed.txt\"
";
    let mut store = DiffReadStore::default();
    let summaries = store
        .load_unified_diff(DiffScope::WorkingTree, octal_and_literal)
        .expect("octal UTF-8 and mixed header diff");
    assert_eq!(summaries.len(), 3);
    let paths: Vec<&str> = summaries.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(paths, vec!["café.txt", "303251.txt", "café renamed.txt"]);
    let snap = store.snapshot(DiffScope::WorkingTree);
    assert_eq!(snap.total_additions, 2);
    assert_eq!(snap.total_deletions, 2);
}

const TYPE_CHANGE_DIFF: &str = "diff --git a/z.txt b/z.txt
--- a/z.txt
+++ b/z.txt
@@ -1 +1 @@
-z1
+z2
diff --git a/link b/link
deleted file mode 100644
--- a/link
+++ /dev/null
@@ -1,2 +0,0 @@
-one
-two
diff --git a/link b/link
new file mode 120000
--- /dev/null
+++ b/link
@@ -0,0 +1 @@
+target
\\ No newline at end of file
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1 +1 @@
-a1
+a2
";

#[test]
fn type_change_merges_into_one_file_at_its_patch_position() {
    let sections = parse_unified_diff(TYPE_CHANGE_DIFF, &DiffParseConfig::default())
        .expect("a git type change names one path twice");
    let section_rows: Vec<(&str, DiffFileStatus)> = sections
        .iter()
        .map(|f| (f.summary.path.as_str(), f.summary.status))
        .collect();
    assert_eq!(
        section_rows,
        vec![
            ("z.txt", DiffFileStatus::Modified),
            ("link", DiffFileStatus::Deleted),
            ("link", DiffFileStatus::Added),
            ("a.txt", DiffFileStatus::Modified),
        ]
    );

    let mut store = DiffReadStore::default();
    let summaries = store
        .load_unified_diff(DiffScope::WorkingTree, TYPE_CHANGE_DIFF)
        .expect("type change");
    let rows: Vec<(&str, DiffFileStatus)> = summaries
        .iter()
        .map(|s| (s.path.as_str(), s.status))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("z.txt", DiffFileStatus::Modified),
            ("link", DiffFileStatus::Modified),
            ("a.txt", DiffFileStatus::Modified),
        ]
    );

    let link = store
        .file_diff(DiffScope::WorkingTree, "link")
        .expect("link");
    assert_eq!(link.hunks.len(), 2);
    assert_eq!(link.hunks[0].lines[0].content, "one");
    assert_eq!(link.hunks[1].lines[0].content, "target");

    // Both apps look up every summary by path, so the per-file counts must add up to the totals.
    let snap = store.snapshot(DiffScope::WorkingTree);
    let (mut additions, mut deletions) = (0, 0);
    for summary in &summaries {
        let file = store
            .file_diff(DiffScope::WorkingTree, &summary.path)
            .expect("listed file");
        assert_eq!(&file.summary, summary);
        additions += file.summary.additions;
        deletions += file.summary.deletions;
    }
    assert_eq!((additions, deletions), (3, 4));
    assert_eq!((snap.total_additions, snap.total_deletions), (3, 4));

    assert!(
        store
            .toggle_reviewed(DiffScope::WorkingTree, "link")
            .expect("toggle")
    );
    store
        .load_unified_diff(DiffScope::WorkingTree, TYPE_CHANGE_DIFF)
        .expect("reload");
    let snap = store.snapshot(DiffScope::WorkingTree);
    assert_eq!((snap.total_files, snap.reviewed_files), (3, 1));
}

#[test]
fn merged_sections_keep_binary_rename_and_truncation_facts() {
    let raw = "\
diff --git a/logo b/logo
deleted file mode 100644
Binary files a/logo and /dev/null differ
diff --git a/logo b/logo
new file mode 120000
--- /dev/null
+++ b/logo
@@ -0,0 +1,2 @@
+target
+second
diff --git a/old.rs b/new.rs
rename from old.rs
rename to new.rs
diff --git a/new.rs b/new.rs
--- a/new.rs
+++ b/new.rs
@@ -1 +1 @@
-a
+b
";
    let mut store = DiffReadStore::new(DiffParseConfig {
        max_lines_per_file: 1,
        ..DiffParseConfig::default()
    });
    let summaries = store
        .load_unified_diff(DiffScope::Staged, raw)
        .expect("merged sections");
    assert_eq!(summaries.len(), 2);
    assert!(!summaries[0].is_binary, "the text half must stay visible");
    assert_eq!(summaries[0].status, DiffFileStatus::Modified);
    assert!(summaries[0].is_truncated);
    assert_eq!(summaries[1].old_path.as_deref(), Some("old.rs"));
    assert_eq!(summaries[1].status, DiffFileStatus::Renamed);
    let logo = store.file_diff(DiffScope::Staged, "logo").expect("logo");
    assert!(logo.truncation_reason.is_some());
}

#[test]
fn malformed_diff_leaves_the_loaded_scope_unchanged() {
    let mut store = DiffReadStore::default();
    store
        .load_unified_diff(DiffScope::WorkingTree, TYPE_CHANGE_DIFF)
        .expect("load");
    let before = store.snapshot(DiffScope::WorkingTree);
    let broken = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1\n-a\n+b\n";
    assert!(matches!(
        store.load_unified_diff(DiffScope::WorkingTree, broken),
        Err(DiffReadError::MalformedDiff { .. })
    ));
    assert_eq!(store.snapshot(DiffScope::WorkingTree), before);
}

#[test]
fn plain_unified_multi_file_and_post_truncation_hunk_totals_stay_accurate() {
    let plain = "\
--- /dev/null
+++ b/new_file.rs
@@ -0,0 +1,2 @@
+fn a() {}
+fn b() {}
--- a/existing.rs
+++ b/existing.rs
@@ -1,2 +1,2 @@
-old1
+new1
 ctx
@@ -10,1 +10,1 @@
-old2
+new2
";
    let mut store = DiffReadStore::new(DiffParseConfig {
        max_total_bytes: 64 * 1024,
        max_file_bytes: 64 * 1024,
        max_lines_per_file: 1,
    });
    let summaries = store
        .load_unified_diff(DiffScope::WorkingTree, plain)
        .expect("plain multi-file diff");
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].path, "new_file.rs");
    assert_eq!(summaries[0].status, DiffFileStatus::Added);
    assert_eq!(summaries[0].additions, 2);
    assert_eq!(summaries[0].deletions, 0);

    assert_eq!(summaries[1].path, "existing.rs");
    assert_eq!(summaries[1].status, DiffFileStatus::Modified);
    // Both hunks counted even after line cap truncated retention on hunk 1.
    assert_eq!(summaries[1].additions, 2);
    assert_eq!(summaries[1].deletions, 2);
    assert!(summaries[1].is_truncated);

    // Oversized hunk header/heading respects max_file_bytes.
    let huge_heading = format!(
        "diff --git a/h.rs b/h.rs\n--- a/h.rs\n+++ b/h.rs\n@@ -1 +1 @@ {}\n-a\n+b\n",
        "x".repeat(300)
    );
    let mut tiny = DiffReadStore::new(DiffParseConfig {
        max_total_bytes: 64 * 1024,
        max_file_bytes: 12,
        max_lines_per_file: 100,
    });
    tiny.load_unified_diff(DiffScope::Staged, &huge_heading)
        .expect("tiny cap");
    let h = tiny.file_diff(DiffScope::Staged, "h.rs").expect("h.rs");
    assert!(h.summary.is_truncated);
    assert!(h.hunks.is_empty());
    assert_eq!(h.summary.additions, 1);
    assert_eq!(h.summary.deletions, 1);
}

#[test]
fn pending_change_queue_is_bounded_and_evicts_oldest() {
    let mut store = DiffReadStore::default();
    store
        .load_unified_diff(DiffScope::WorkingTree, SAMPLE_MULTI_FILE_DIFF)
        .expect("load");
    let cap = super::store::MAX_PENDING_DIFF_CHANGES;
    for _ in 0..(cap + 64) {
        store
            .toggle_reviewed(DiffScope::WorkingTree, "src/lib.rs")
            .expect("toggle");
    }
    assert_eq!(store.pending_changes(), cap as u64);
    let batch = store.drain_changes(u64::MAX);
    assert_eq!(batch.changes.len(), cap);
    assert_eq!(batch.revision, store.revision());
    assert_eq!(store.pending_changes(), 0);
}
