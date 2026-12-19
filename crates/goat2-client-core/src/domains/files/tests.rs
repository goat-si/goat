use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    FileEntryKind, FileTreeEntryInput, FilesDomainError, FilesStore, normalize_directory_path,
    normalize_workspace_path,
};

#[test]
fn path_normalization_rejects_traversal_absolute_backslash_drive_and_nul() {
    assert_eq!(
        normalize_workspace_path("./src//domains/mod.rs").expect("valid"),
        "src/domains/mod.rs"
    );
    assert_eq!(normalize_directory_path("").expect("root"), "");
    assert_eq!(normalize_directory_path(".").expect("dot root"), "");
    assert_eq!(normalize_directory_path("./src/").expect("dir"), "src");

    for bad in [
        "..",
        "../secret.txt",
        "src/../../etc/passwd",
        "src/foo/..",
        "/etc/passwd",
        "~/id_rsa",
        "./~/id_rsa",
        ".//~/secret",
        "src\\main.rs",
        "C:foo/bar",
        "C:/Windows/win.ini",
        "./C:/Windows/win.ini",
        "./c:/x",
        ".//D:bar",
        "src/a\0b.rs",
        "src/a\nb.rs",
        ".\n",
        "\t",
    ] {
        assert!(
            matches!(
                normalize_workspace_path(bad),
                Err(FilesDomainError::PathOutsideWorkspace { .. })
            ),
            "expected PathOutsideWorkspace for workspace path {bad:?}"
        );
        assert!(
            matches!(
                normalize_directory_path(bad),
                Err(FilesDomainError::PathOutsideWorkspace { .. })
            ),
            "expected PathOutsideWorkspace for directory path {bad:?}"
        );
    }

    assert!(matches!(
        normalize_workspace_path(""),
        Err(FilesDomainError::Domain(_))
    ));
}

#[test]
fn lazy_directory_expansion_and_visible_tree_projection() {
    let mut store = FilesStore::default();
    store
        .set_directory_entries(
            "",
            vec![
                FileTreeEntryInput {
                    path: "README.md".into(),
                    kind: FileEntryKind::File,
                    size_bytes: Some(120),
                    ignored: false,
                },
                FileTreeEntryInput {
                    path: "src".into(),
                    kind: FileEntryKind::Directory,
                    size_bytes: None,
                    ignored: false,
                },
            ],
        )
        .expect("root listing");

    // Directories sort before files.
    let initial = store.visible_tree();
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].path, "src");
    assert_eq!(initial[0].depth, 0);
    assert!(!initial[0].expanded);
    assert!(!initial[0].loaded);
    assert_eq!(initial[1].path, "README.md");

    // Expanding an unloaded directory reports needs_load = true.
    assert!(store.set_dir_expanded("src", true).expect("expand src"));
    assert!(store.is_dir_expanded("src").expect("expanded"));
    assert!(!store.is_dir_loaded("src").expect("not loaded yet"));

    // Child outside `src` is rejected.
    assert!(matches!(
        store.set_directory_entries(
            "src",
            vec![FileTreeEntryInput {
                path: "other/lib.rs".into(),
                kind: FileEntryKind::File,
                size_bytes: Some(10),
                ignored: false,
            }]
        ),
        Err(FilesDomainError::PathOutsideWorkspace { .. })
    ));

    // Loading `src` populates nested visible entries at depth 1.
    store
        .set_directory_entries(
            "src",
            vec![FileTreeEntryInput {
                path: "src/lib.rs".into(),
                kind: FileEntryKind::File,
                size_bytes: Some(500),
                ignored: false,
            }],
        )
        .expect("load src");

    let expanded = store.visible_tree();
    assert_eq!(expanded.len(), 3);
    assert_eq!(expanded[0].path, "src");
    assert!(expanded[0].expanded);
    assert!(expanded[0].loaded);
    assert_eq!(expanded[1].path, "src/lib.rs");
    assert_eq!(expanded[1].depth, 1);
    assert_eq!(expanded[2].path, "README.md");

    // Re-expanding already loaded dir does not need reload.
    assert!(!store.set_dir_expanded("src", false).expect("collapse"));
    assert_eq!(store.visible_tree().len(), 2);
    assert!(!store.set_dir_expanded("src", true).expect("re-expand"));
}

#[test]
fn file_preview_line_range_slicing_caps_and_search_ranking() {
    let mut store = FilesStore::new(128, 2, 2);
    store
        .set_directory_entries(
            "",
            vec![
                FileTreeEntryInput {
                    path: "src".into(),
                    kind: FileEntryKind::Directory,
                    size_bytes: None,
                    ignored: false,
                },
                FileTreeEntryInput {
                    path: "lib.rs".into(),
                    kind: FileEntryKind::File,
                    size_bytes: Some(20),
                    ignored: false,
                },
            ],
        )
        .expect("root");
    store
        .set_directory_entries(
            "src",
            vec![
                FileTreeEntryInput {
                    path: "src/lib_helper.rs".into(),
                    kind: FileEntryKind::File,
                    size_bytes: Some(20),
                    ignored: false,
                },
                FileTreeEntryInput {
                    path: "src/main.rs".into(),
                    kind: FileEntryKind::File,
                    size_bytes: Some(20),
                    ignored: false,
                },
            ],
        )
        .expect("src");

    // Oversized preview rejected.
    let big = "a".repeat(200);
    assert!(matches!(
        store.cache_file_preview("lib.rs", &big, false, 200),
        Err(FilesDomainError::FileTooLarge { bytes: 200, .. })
    ));

    let sample = "line1\r\nline2\nline3\nline4";
    let meta = store
        .cache_file_preview("lib.rs", sample, false, sample.len() as u64)
        .expect("cache preview");
    assert_eq!(meta.total_lines, 4);
    assert!(!meta.truncated);

    // Invalid range rejected.
    assert!(matches!(
        store.slice_file_lines("lib.rs", 0, 2),
        Err(FilesDomainError::InvalidRange { .. })
    ));
    assert!(matches!(
        store.slice_file_lines("lib.rs", 3, 2),
        Err(FilesDomainError::InvalidRange { .. })
    ));

    // Slice capped to max_slice_lines=2 with has_more=true.
    let slice1 = store.slice_file_lines("lib.rs", 1, 10).expect("slice 1");
    assert_eq!(slice1.start_line, 1);
    assert_eq!(slice1.end_line, 2);
    assert!(slice1.has_more);
    assert_eq!(slice1.lines[0].text, "line1");
    assert_eq!(slice1.lines[1].text, "line2");

    let slice2 = store.slice_file_lines("lib.rs", 3, 4).expect("slice 2");
    assert_eq!(slice2.end_line, 4);
    assert!(!slice2.has_more);
    assert_eq!(slice2.lines[1].text, "line4");

    // Search ranks exact filename > prefix > contains.
    let matches = store.search_files("lib.rs", 10);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].path, "lib.rs");
    assert_eq!(matches[0].score, 100);

    let prefix_matches = store.search_files("lib", 10);
    assert_eq!(prefix_matches.len(), 2);
    assert_eq!(prefix_matches[0].path, "lib.rs");
    assert_eq!(prefix_matches[1].path, "src/lib_helper.rs");

    let batch = store.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert_eq!(batch.from_revision, 0);
    assert_eq!(batch.revision, store.revision());
    assert!(!batch.has_more);
}

#[test]
fn directory_replacement_recursively_invalidates_descendants_and_preview_eviction_works() {
    let mut store = FilesStore::new(1024, 100, 2);
    store
        .set_directory_entries(
            "",
            vec![
                FileTreeEntryInput {
                    path: "src".into(),
                    kind: FileEntryKind::Directory,
                    size_bytes: None,
                    ignored: false,
                },
                FileTreeEntryInput {
                    path: "src2".into(),
                    kind: FileEntryKind::Directory,
                    size_bytes: None,
                    ignored: false,
                },
            ],
        )
        .expect("root");
    store.set_dir_expanded("src", true).expect("expand src");
    store
        .set_directory_entries(
            "src",
            vec![FileTreeEntryInput {
                path: "src/a.rs".into(),
                kind: FileEntryKind::File,
                size_bytes: Some(10),
                ignored: false,
            }],
        )
        .expect("load src");
    store
        .set_directory_entries(
            "src2",
            vec![FileTreeEntryInput {
                path: "src2/keep.rs".into(),
                kind: FileEntryKind::File,
                size_bytes: Some(10),
                ignored: false,
            }],
        )
        .expect("load src2");
    store
        .cache_file_preview("src/a.rs", "hello", false, 5)
        .expect("preview a");
    store
        .cache_file_preview("src2/keep.rs", "keep", false, 4)
        .expect("preview keep");

    // Replacing root without `src` purges `src/a.rs` from search, previews, and loaded dirs
    // while leaving `src2` untouched (component-aware prefix matching).
    store
        .set_directory_entries(
            "",
            vec![FileTreeEntryInput {
                path: "src2".into(),
                kind: FileEntryKind::Directory,
                size_bytes: None,
                ignored: false,
            }],
        )
        .expect("replace root without src");

    assert!(store.search_files("a.rs", 10).is_empty());
    assert_eq!(store.search_files("keep.rs", 10).len(), 1);
    assert!(!store.is_dir_loaded("src").expect("loaded check"));
    assert!(matches!(
        store.slice_file_lines("src/a.rs", 1, 1),
        Err(FilesDomainError::FileNotFound { .. })
    ));
    assert!(store.slice_file_lines("src2/keep.rs", 1, 1).is_ok());

    // Re-adding `src` requires lazy load again.
    store
        .set_directory_entries(
            "",
            vec![FileTreeEntryInput {
                path: "src".into(),
                kind: FileEntryKind::Directory,
                size_bytes: None,
                ignored: false,
            }],
        )
        .expect("re-add src");
    assert!(store.set_dir_expanded("src", true).expect("needs_load"));
}
