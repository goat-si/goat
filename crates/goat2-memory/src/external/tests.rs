use super::*;
use std::os::unix::fs::symlink;

#[test]
fn identity_check_refuses_a_symlink_swapped_back_after_open() {
    let base = tempfile::Builder::new()
        .prefix("memv3-swap-")
        .tempdir()
        .unwrap();
    let root = base.path().join("vault");
    let outside = base.path().join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let root = fs::canonicalize(&root).unwrap();
    fs::write(outside.join("secret.md"), "outside text").unwrap();
    let target = root.join("note.md");
    // At open time the path is a symlink to a file outside the root ...
    symlink(outside.join("secret.md"), &target).unwrap();
    let got = read_verified_file_with_hook(&root, &target, 1024, || {
        // ... and before the check it is a regular file inside the root again.
        fs::remove_file(&target).unwrap();
        fs::write(&target, "inside text").unwrap();
    })
    .unwrap();
    assert_eq!(got, None, "the handle still points outside the root");
    // Without a swap the same path reads normally.
    assert_eq!(
        read_verified_file(&root, &target, 1024).unwrap().as_deref(),
        Some(b"inside text".as_slice())
    );
}

fn race_fixture() -> (tempfile::TempDir, PathBuf, ExternalSource) {
    let base = tempfile::Builder::new()
        .prefix("memv3-race-")
        .tempdir()
        .unwrap();
    let root = fs::canonicalize(base.path()).unwrap();
    let vault = root.join("vault");
    let memory = root.join("memory");
    fs::create_dir_all(&vault).unwrap();
    fs::create_dir_all(&memory).unwrap();
    fs::write(
        vault.join("people.md"),
        "Dana Kim prefers morning meetings.\n",
    )
    .unwrap();
    fs::write(
        vault.join("travel.md"),
        "Passport renewal needs two photos.\n",
    )
    .unwrap();
    let src = ExternalSource {
        id: "src-race".to_owned(),
        path: vault.to_string_lossy().into_owned(),
        label: "Notes".to_owned(),
        added_at: "2026-12-12T00:00:00Z".to_owned(),
    };
    (base, memory, src)
}

#[test]
fn forget_committed_during_a_pass_stays_forgotten() {
    let (_base, memory, src) = race_fixture();
    let mut pass = ExternalIndex::open(&memory).unwrap();
    let mut other = ExternalIndex::open(&memory).unwrap();
    let sources = vec![(src.id.clone(), src.label.clone())];
    pass.index_source_with_hook(&src, &[], || {
        // A forget commits after the pass walked the folder and before it writes.
        other.suppress_path("external/src-race/people.md").unwrap();
    })
    .unwrap();
    assert!(
        pass.search("morning meetings", &sources, 10, &[])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        pass.read(
            "external/src-race/people.md",
            std::slice::from_ref(&src.id),
            &[]
        )
        .unwrap(),
        None
    );
    assert_eq!(pass.search("passport", &sources, 10, &[]).unwrap().len(), 1);
}

#[test]
fn remove_committed_during_a_pass_leaves_nothing() {
    let (_base, memory, src) = race_fixture();
    let mut pass = ExternalIndex::open(&memory).unwrap();
    let mut other = ExternalIndex::open(&memory).unwrap();
    let sources = vec![(src.id.clone(), src.label.clone())];
    let err = pass
        .index_source_with_hook(&src, &[], || {
            other.remove_source(&src.id).unwrap();
        })
        .unwrap_err();
    assert_eq!(err.code, "external_source_unknown");
    assert!(
        pass.search("passport", &sources, 10, &[])
            .unwrap()
            .is_empty()
    );
    assert_eq!(pass.status(&src).unwrap().file_count, 0);
    // A later pass for the removed id cannot bring it back either.
    assert!(pass.index_source(&src, &[]).is_err());
    assert!(
        pass.search("passport", &sources, 10, &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn deny_policy_matches_components_anywhere() {
    assert!(denied_reason(Path::new("/data/u/Library/Keychains/x.md")).is_some());
    assert!(denied_reason(Path::new("/data/u/notes/.git/x.md")).is_some());
    assert!(denied_reason(Path::new("/etc/hosts")).is_some());
    assert!(denied_reason(Path::new("/data/u/AppData/Roaming/x.md")).is_some());
    assert!(denied_reason(Path::new("/data/u/notes/Library/x.md")).is_none());
    assert!(denied_reason(Path::new("/data/u/notes/daily/x.md")).is_none());
}

#[test]
fn external_paths_refuse_traversal() {
    assert_eq!(
        parse_external_path("external/src-1/a/b.md"),
        Some(("src-1".to_owned(), "a/b.md".to_owned()))
    );
    for bad in [
        "external/src-1/../x.md",
        "external/src-1/.hidden/x.md",
        "external/../x.md",
        "external/src-1/",
        "external/src-1//x.md",
        "projects/x.md",
    ] {
        assert_eq!(parse_external_path(bad), None, "{bad}");
    }
}

#[test]
fn external_sqlite_uses_incremental_auto_vacuum_and_non_blocking_reclaim() {
    let dir = tempfile::tempdir().unwrap();
    let mut idx = ExternalIndex::open(dir.path()).unwrap();
    let auto_vacuum: i64 = idx
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        auto_vacuum, 2,
        "external.sqlite must use INCREMENTAL auto_vacuum"
    );

    let blob = "x".repeat(3_500);
    {
        let tx = idx.conn.transaction().unwrap();
        for i in 0..400u32 {
            tx.execute(
                "INSERT INTO files (source_id, rel_path, size, mtime_ns, sha256, content, indexed_at)
                     VALUES (?1, ?2, ?3, 1, 'h', ?4, '2026-12-13T00:00:00Z')",
                params!["src-1", format!("f{i}.md"), blob.len() as i64, &blob],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    idx.conn
        .execute("DELETE FROM files WHERE source_id = 'src-1'", [])
        .unwrap();
    let before: i64 = idx
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(before > 20, "expected freelist pages > 20, got {before}");
    maintain_external_sqlite(&idx.conn, false);
    let after: i64 = idx
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(
        after < before,
        "expected incremental vacuum to shrink freelist ({before} -> {after})"
    );
    assert!(
        before - after <= i64::from(EXTERNAL_VACUUM_MAX_PAGES),
        "reclaim must stay bounded to <= {EXTERNAL_VACUUM_MAX_PAGES} pages"
    );

    let reader = Connection::open(dir.path().join(INDEX_DIR).join(INDEX_DB_FILE)).unwrap();
    reader
        .execute_batch("BEGIN DEFERRED; SELECT count(*) FROM files;")
        .unwrap();
    let started = std::time::Instant::now();
    let removed = idx.remove_source("src-1").unwrap();
    assert_eq!(removed, 0);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "remove_source checkpoint blocked on concurrent reader: {:?}",
        started.elapsed()
    );
    let _ = reader.execute_batch("COMMIT;");
}
