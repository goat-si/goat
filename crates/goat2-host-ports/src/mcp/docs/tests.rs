use super::*;

/// #5518: a person or agent looking for how to bring GOAT 1 history over finds the guide.
#[test]
fn searching_for_a_goat1_import_finds_the_migration_guide() {
    for query in ["import GOAT 1 threads", "statev2.sqlite", "reindex-threads"] {
        let res = search_docs(
            DocsSearchArgs {
                query: query.into(),
                limit: Some(3),
                scope: Some(DocsScope::Bundled),
                cursor: None,
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("expected ok: {res:?}");
        };
        assert_eq!(
            value["matches"][0]["path"], "bundled/moving-from-goat1.md",
            "{query}: {value}"
        );
    }
}

#[test]
fn bundled_docs_search_ranks_paginates_and_truncates() {
    let res = search_docs(
        DocsSearchArgs {
            query: "symlinkDirectories buildOutputs".into(),
            limit: Some(5),
            scope: Some(DocsScope::Bundled),
            cursor: None,
        },
        None,
        None,
    );
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected ok: {res:?}");
    };
    let matches = value["matches"].as_array().unwrap();
    assert!(!matches.is_empty());
    assert_eq!(matches[0]["path"], "bundled/worktrees.md");
    assert_eq!(matches[0]["source"], "bundled");
    assert!(matches[0]["line"].as_u64().unwrap() >= 1);
    assert_eq!(value["truncated"], false);
    assert!(value["nextCursor"].is_null());

    // Paginate across all bundled docs matching "GOAT" with limit=2.
    let mut cursor: Option<String> = None;
    let mut seen_paths: Vec<String> = Vec::new();
    let mut expected_total: Option<usize> = None;
    let mut pages = 0;
    loop {
        pages += 1;
        assert!(pages <= 20, "cursor pagination did not terminate");
        let page = search_docs(
            DocsSearchArgs {
                query: "GOAT".into(),
                limit: Some(2),
                scope: Some(DocsScope::Bundled),
                cursor: cursor.clone(),
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value: pv, .. } = page else {
            panic!("expected ok page {pages}: {page:?}");
        };
        let total = pv["total"].as_u64().unwrap() as usize;
        assert!(total >= 8, "expected broad bundled guide coverage");
        if let Some(prev_total) = expected_total {
            assert_eq!(total, prev_total);
        } else {
            expected_total = Some(total);
        }
        let page_matches = pv["matches"].as_array().unwrap();
        assert!(!page_matches.is_empty());
        assert!(page_matches.len() <= 2);
        for item in page_matches {
            let p = item["path"].as_str().unwrap().to_owned();
            assert!(!seen_paths.contains(&p), "duplicate path across pages: {p}");
            seen_paths.push(p);
        }
        if pv["truncated"] == true {
            cursor = Some(
                pv["nextCursor"]
                    .as_str()
                    .expect("truncated search must emit nextCursor")
                    .to_owned(),
            );
        } else {
            assert!(pv["nextCursor"].is_null());
            break;
        }
    }
    assert_eq!(seen_paths.len(), expected_total.unwrap());
    assert!(pages >= 2);
}

#[test]
fn bundled_guides_cover_all_advertised_topics() {
    let listed = read_doc(DocsReadArgs::default(), None, None);
    let SurfaceResult::Ok { value, .. } = listed else {
        panic!("expected ok guide listing: {listed:?}");
    };
    let guides = value["guides"].as_array().unwrap();
    assert_eq!(guides.len(), BUNDLED_DOCS.len());
    assert_eq!(
        value["total"].as_u64().unwrap() as usize,
        BUNDLED_DOCS.len()
    );
    assert_eq!(value["truncated"], false);
    assert!(value["nextCursor"].is_null());

    for topic in [
        "getting-started",
        "setup-and-configuration",
        "providers",
        "fleet-and-remote",
        "settings-and-environment",
        "worktrees",
        "slots-and-cli",
        "troubleshooting",
    ] {
        let expected = format!("bundled/{topic}.md");
        assert!(
            guides.iter().any(|g| g["path"] == expected),
            "missing bundled guide {expected} in listing"
        );
    }

    // Verify search finds dedicated guides for advertised topics.
    for (query, expected_path) in [
        (
            "provider.check provider.set_default",
            "bundled/providers.md",
        ),
        ("machine.trust remote mesh", "bundled/fleet-and-remote.md"),
        ("runtime slots CLI", "bundled/slots-and-cli.md"),
        (
            "troubleshooting locked worktree",
            "bundled/troubleshooting.md",
        ),
    ] {
        let res = search_docs(
            DocsSearchArgs {
                query: query.into(),
                limit: Some(3),
                scope: Some(DocsScope::Bundled),
                cursor: None,
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value: sv, .. } = res else {
            panic!("expected ok for {query}: {res:?}");
        };
        assert_eq!(
            sv["matches"][0]["path"], expected_path,
            "unexpected top match for {query}: {sv}"
        );
    }
}

#[test]
fn search_rejects_empty_and_invalid_queries_and_cursors() {
    for bad in ["", "   ", "hello\0world", "line1\nline2"] {
        let res = search_docs(
            DocsSearchArgs {
                query: bad.into(),
                limit: None,
                scope: None,
                cursor: None,
            },
            None,
            None,
        );
        assert!(
            matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
            "expected invalid request for {bad:?}, got {res:?}"
        );
    }
    let bad_limit = search_docs(
        DocsSearchArgs {
            query: "worktree".into(),
            limit: Some(0),
            scope: None,
            cursor: None,
        },
        None,
        None,
    );
    assert!(matches!(
        bad_limit,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
    ));
    for bad_cursor in ["", "bogus", "offset:-1", "offset:abc", "line:1"] {
        let res = search_docs(
            DocsSearchArgs {
                query: "worktree".into(),
                limit: Some(5),
                scope: None,
                cursor: Some(bad_cursor.into()),
            },
            None,
            None,
        );
        assert!(
            matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
            "expected invalid cursor rejection for {bad_cursor:?}, got {res:?}"
        );
    }
}

#[test]
fn docs_read_without_path_lists_bundled_and_workspace_guides_with_pagination() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("guides")).unwrap();
    std::fs::write(docs.join("guides/alpha.md"), "# Alpha Guide\nDetails.\n").unwrap();
    std::fs::write(docs.join("notes.adoc"), "# AsciiDoc Notes\nDetails.\n").unwrap();
    // Non-doc extension must not appear in guide list.
    std::fs::write(docs.join("helper.sh"), "#!/bin/sh\necho hi\n").unwrap();

    let first = read_doc(
        DocsReadArgs {
            max_lines: Some(3),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: fv, .. } = first else {
        panic!("expected ok: {first:?}");
    };
    let total = fv["total"].as_u64().unwrap() as usize;
    assert_eq!(total, BUNDLED_DOCS.len() + 2);
    assert_eq!(fv["guides"].as_array().unwrap().len(), 3);
    assert_eq!(fv["truncated"], true);
    let mut cursor = fv["nextCursor"].as_str().unwrap().to_owned();
    let mut all_paths: Vec<String> = fv["guides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["path"].as_str().unwrap().to_owned())
        .collect();

    loop {
        let next = read_doc(
            DocsReadArgs {
                max_lines: Some(4),
                cursor: Some(cursor),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: nv, .. } = next else {
            panic!("expected ok: {next:?}");
        };
        for g in nv["guides"].as_array().unwrap() {
            all_paths.push(g["path"].as_str().unwrap().to_owned());
        }
        if nv["truncated"] == true {
            cursor = nv["nextCursor"].as_str().unwrap().to_owned();
        } else {
            assert!(nv["nextCursor"].is_null());
            break;
        }
    }
    assert_eq!(all_paths.len(), total);
    assert!(all_paths.contains(&"docs/guides/alpha.md".to_owned()));
    assert!(all_paths.contains(&"docs/notes.adoc".to_owned()));
    assert!(!all_paths.iter().any(|p| p.ends_with(".sh")));
}

#[test]
fn docs_read_supports_page_alias_section_jump_and_cursor_continuation() {
    // Jump to section via `page` alias and paginate with `nextCursor`.
    let first = read_doc(
        DocsReadArgs {
            page: Some("bundled/worktrees.md".into()),
            section: Some("goat.json Fields".into()),
            max_lines: Some(3),
            ..Default::default()
        },
        None,
        None,
    );
    let SurfaceResult::Ok { value: fv, .. } = first else {
        panic!("expected ok: {first:?}");
    };
    assert_eq!(fv["path"], "bundled/worktrees.md");
    assert_eq!(fv["section"], "`goat.json` Fields");
    assert!(
        fv["content"]
            .as_str()
            .unwrap()
            .starts_with("## `goat.json` Fields")
    );
    assert_eq!(fv["truncated"], true);
    let next_cursor = fv["nextCursor"].as_str().unwrap().to_owned();
    let end_line_1 = fv["endLine"].as_u64().unwrap();

    let second = read_doc(
        DocsReadArgs {
            page: Some("bundled/worktrees.md".into()),
            cursor: Some(next_cursor),
            max_lines: Some(100),
            ..Default::default()
        },
        None,
        None,
    );
    let SurfaceResult::Ok { value: sv, .. } = second else {
        panic!("expected ok: {second:?}");
    };
    assert_eq!(sv["startLine"].as_u64().unwrap(), end_line_1 + 1);
    assert_eq!(sv["truncated"], false);
    assert!(sv["nextCursor"].is_null());
    assert!(
        sv["content"]
            .as_str()
            .unwrap()
            .contains("symlinkDirectories")
    );

    // Missing section returns NotFound cleanly.
    let missing = read_doc(
        DocsReadArgs {
            path: Some("bundled/worktrees.md".into()),
            section: Some("Nonexistent Heading".into()),
            ..Default::default()
        },
        None,
        None,
    );
    assert!(matches!(
        missing,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::NotFound && error.reason == "section_not_found"
    ));

    // Conflicting path and page returns InvalidRequest.
    let conflict = read_doc(
        DocsReadArgs {
            path: Some("bundled/worktrees.md".into()),
            page: Some("bundled/providers.md".into()),
            ..Default::default()
        },
        None,
        None,
    );
    assert!(matches!(
        conflict,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
    ));
}

#[test]
fn workspace_docs_search_and_read_with_utf8_byte_and_line_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("guides")).unwrap();
    std::fs::write(
        docs.join("guides/deploy.md"),
        "# Deployment Guide\nLine 2: alpha 😀 beta\nLine 3: gamma\nLine 4: delta\n",
    )
    .unwrap();
    // Hidden file and binary file must be ignored by search.
    std::fs::write(docs.join(".secret.md"), "Deployment Guide secret").unwrap();
    std::fs::write(docs.join("binary.md"), b"Deployment\0Guide").unwrap();

    let search = search_docs(
        DocsSearchArgs {
            query: "Deployment Guide".into(),
            limit: Some(10),
            scope: Some(DocsScope::Workspace),
            cursor: None,
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: sv, .. } = search else {
        panic!("expected ok: {search:?}");
    };
    let matches = sv["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["path"], "docs/guides/deploy.md");
    assert_eq!(matches[0]["source"], "workspace");
    assert_eq!(matches[0]["title"], "Deployment Guide");

    // Read bounded by startLine + maxLines, then follow nextCursor to EOF.
    let read = read_doc(
        DocsReadArgs {
            path: Some("guides/deploy.md".into()),
            start_line: Some(2),
            max_lines: Some(2),
            max_bytes: Some(1024),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: rv, .. } = read else {
        panic!("expected ok: {read:?}");
    };
    assert_eq!(rv["path"], "docs/guides/deploy.md");
    assert_eq!(rv["source"], "workspace");
    assert_eq!(rv["totalLines"], 4);
    assert_eq!(rv["startLine"], 2);
    assert_eq!(rv["endLine"], 3);
    assert_eq!(rv["truncated"], true);
    assert_eq!(rv["nextCursor"], "line:4");
    assert_eq!(rv["content"], "Line 2: alpha 😀 beta\nLine 3: gamma");

    let cont = read_doc(
        DocsReadArgs {
            path: Some("guides/deploy.md".into()),
            cursor: Some(rv["nextCursor"].as_str().unwrap().into()),
            max_lines: Some(2),
            max_bytes: Some(1024),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: cv, .. } = cont else {
        panic!("expected ok: {cont:?}");
    };
    assert_eq!(cv["startLine"], 4);
    assert_eq!(cv["endLine"], 4);
    assert_eq!(cv["truncated"], false);
    assert!(cv["nextCursor"].is_null());
    assert_eq!(cv["content"], "Line 4: delta");

    // Read bounded by maxBytes in the middle of a multi-byte UTF-8 emoji and continue!
    let tiny = read_doc(
        DocsReadArgs {
            path: Some("docs/guides/deploy.md".into()),
            start_line: Some(2),
            max_lines: Some(10),
            max_bytes: Some(16), // lands inside the 4-byte emoji
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: tv, .. } = tiny else {
        panic!("expected ok: {tiny:?}");
    };
    let content = tv["content"].as_str().unwrap();
    assert!(content.len() <= 16);
    assert_eq!(content, "Line 2: alpha ");
    assert_eq!(tv["truncated"], true);
    let mid_cursor = tv["nextCursor"].as_str().unwrap().to_owned();

    let tiny_next = read_doc(
        DocsReadArgs {
            path: Some("docs/guides/deploy.md".into()),
            cursor: Some(mid_cursor),
            max_lines: Some(10),
            max_bytes: Some(16),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: tnv, .. } = tiny_next else {
        panic!("expected ok: {tiny_next:?}");
    };
    assert_eq!(tnv["content"], "😀 beta");
    assert_eq!(tnv["truncated"], true);
    assert_eq!(tnv["nextCursor"], "line:3");
}

#[test]
fn docs_read_enforces_extension_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("run.sh"), "#!/bin/sh\necho secret\n").unwrap();
    std::fs::write(docs.join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(docs.join("config.json"), "{\"token\": \"nope\"}\n").unwrap();
    std::fs::write(docs.join("guide.adoc"), "# AsciiDoc Guide\nHello.\n").unwrap();

    for disallowed in [
        "docs/run.sh",
        "run.sh",
        "docs/main.rs",
        "main.rs",
        "docs/config.json",
        "config.json",
    ] {
        let res = read_doc(
            DocsReadArgs {
                path: Some(disallowed.into()),
                ..Default::default()
            },
            Some(dir.path()),
            None,
        );
        assert!(
            matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
            "expected InvalidRequest for disallowed extension {disallowed:?}, got {res:?}"
        );
    }

    // Allowed .adoc extension succeeds.
    let allowed = read_doc(
        DocsReadArgs {
            path: Some("docs/guide.adoc".into()),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value, .. } = allowed else {
        panic!("expected ok for .adoc: {allowed:?}");
    };
    assert_eq!(value["title"], "AsciiDoc Guide");

    // Bare bundled topic name without extension still resolves to bundled guide.
    let bare = read_doc(
        DocsReadArgs {
            path: Some("worktrees".into()),
            ..Default::default()
        },
        Some(dir.path()),
        None,
    );
    let SurfaceResult::Ok { value: bv, .. } = bare else {
        panic!("expected ok for bare bundled topic: {bare:?}");
    };
    assert_eq!(bv["path"], "bundled/worktrees.md");
    assert_eq!(bv["source"], "bundled");
}

#[cfg(unix)]
#[test]
fn docs_read_rejects_traversal_and_symlink_escapes_without_leaking_paths() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let docs = workspace.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    let outside_secret = dir.path().join("outside-secret.txt");
    std::fs::write(&outside_secret, "TOP_SECRET_OUTSIDE_FILE").unwrap();
    let real_doc = docs.join("real.md");
    std::fs::write(&real_doc, "# Real Doc\nAllowed content.\n").unwrap();

    // Symlink inside docs/ pointing outside docs/.
    std::os::unix::fs::symlink(&outside_secret, docs.join("escape.md")).unwrap();
    // Symlink inside docs/ pointing to another file inside docs/ (must also be rejected).
    let internal_link = docs.join("internal-link.md");
    std::os::unix::fs::symlink(&real_doc, &internal_link).unwrap();
    // Dangling symlink inside docs/.
    std::os::unix::fs::symlink(dir.path().join("missing.md"), docs.join("dangling.md")).unwrap();
    // Subdirectory (non-regular file).
    std::fs::create_dir_all(docs.join("subdir")).unwrap();

    // Direct O_NOFOLLOW syscall check: opening a symlink directly must fail with ELOOP.
    let open_err = open_regular_file_nofollow(&internal_link)
        .expect_err("O_NOFOLLOW must reject opening a symlink");
    assert_eq!(open_err.raw_os_error(), Some(libc::ELOOP));

    let traversal_cases = [
        "../outside-secret.txt",
        "docs/../../outside-secret.txt",
        "/etc/passwd",
        "C:\\Windows\\win.ini",
        "guides\\..\\secret.md",
        "foo\0bar.md",
        "~/.ssh/id_rsa",
        ".git/config",
        "escape.md",
        "docs/escape.md",
        "internal-link.md",
        "docs/internal-link.md",
        "dangling.md",
        "subdir",
    ];

    let dir_str = dir.path().display().to_string();
    for bad in traversal_cases {
        let res = read_doc(
            DocsReadArgs {
                path: Some(bad.into()),
                ..Default::default()
            },
            Some(&workspace),
            None,
        );
        let SurfaceResult::Error { error } = res else {
            panic!("expected rejection for {bad:?}, got {res:?}");
        };
        assert!(
            matches!(
                error.code,
                ErrorCode::InvalidRequest | ErrorCode::PermissionDenied
            ),
            "unexpected error code for {bad:?}: {error:?}"
        );
        assert!(
            !error.message.contains(&dir_str) && !error.message.contains("TOP_SECRET_OUTSIDE_FILE"),
            "error leaked host path or secret for {bad:?}: {}",
            error.message
        );
    }
}
