use super::*;

#[test]
fn interrupted_staging_reopens_and_rejects_holes_conflicts_and_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let first = vec![7; CHUNK];
    let body = [first.as_slice(), b"tail"].concat();
    let digest = hash(&body);
    {
        let mut db = Store::open(dir.path()).unwrap();
        db.start("copy", "revision", b"meta", &digest, body.len())
            .unwrap();
        assert!(
            db.append("copy", "revision", 1, b"tail", &hash(b"tail"))
                .is_err()
        );
        assert!(db.append("copy", "revision", 0, &first, &digest).is_err());
        assert!(db.append("copy", "revision", 0, b"x", &hash(b"x")).is_err());
        assert_eq!(
            db.append("copy", "revision", 0, &first, &hash(&first))
                .unwrap(),
            1
        );
        assert!(db.load("copy", "revision").is_err());
    }
    let mut db = Store::open(dir.path()).unwrap();
    assert_eq!(
        db.start("copy", "revision", b"meta", &digest, body.len())
            .unwrap(),
        1
    );
    assert!(
        db.start("copy", "revision", b"different", &digest, body.len())
            .is_err()
    );
    assert_eq!(
        db.append("copy", "revision", 0, &first, &hash(&first))
            .unwrap(),
        1
    );
    let changed = vec![8; CHUNK];
    assert!(
        db.append("copy", "revision", 0, &changed, &hash(&changed))
            .is_err()
    );
    assert!(
        db.append("copy", "older", 1, b"tail", &hash(b"tail"))
            .is_err()
    );
    db.append("copy", "revision", 1, b"tail", &hash(b"tail"))
        .unwrap();
    assert_eq!(
        db.load("copy", "revision").unwrap(),
        (b"meta".to_vec(), body)
    );
    assert!(db.append("copy", "revision", 2, b"x", &hash(b"x")).is_err());
}

#[test]
fn delta_reuses_only_verified_blocks_and_checks_whole_digest() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let body = vec![4; CHUNK];
    db.start("copy", "a", b"v1", &hash(&body), CHUNK).unwrap();
    db.append("copy", "a", 0, &body, &hash(&body)).unwrap();
    db.start("copy", "b", b"v2", &hash(b"invalid"), CHUNK)
        .unwrap();
    assert!(!db.reuse("copy", "b", 0, &hash(b"bad")).unwrap());
    assert!(db.reuse("copy", "b", 0, &hash(&body)).unwrap());
    assert!(db.load("copy", "b").is_err());
    assert!(
        db.start("copy", "c", b"v3", &hash(&body), usize::MAX)
            .is_err()
    );
}

#[cfg(any(unix, windows))]
#[test]
fn rejects_hard_linked_spool_and_sidecars_before_writing() {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, []).unwrap();
        std::fs::hard_link(&other, dir.path().join(format!("{DB_NAME}{suffix}"))).unwrap();
        let result = Store::open(dir.path());
        assert_eq!(std::fs::metadata(&other).unwrap().len(), 0, "{suffix}");
        assert_eq!(
            result.err().as_deref(),
            Some("linked hub spool"),
            "{suffix}"
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_linked_database_and_sidecars() {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("elsewhere", dir.path().join(format!("{DB_NAME}{suffix}")))
            .unwrap();
        assert!(Store::open(dir.path()).is_err());
        assert!(!dir.path().join("elsewhere").exists());
    }
}

#[test]
fn sealed_copy_is_persistent_and_identical_replay_only() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = vec![8; CHUNK + 3];
    {
        let mut db = Store::open(dir.path()).unwrap();
        db.save("sender", "one", b"meta", &bytes).unwrap();
    }
    let mut db = Store::open(dir.path()).unwrap();
    assert_eq!(db.meta("sender", "one").unwrap().unwrap(), b"meta");
    db.save("sender", "one", b"meta", &bytes).unwrap();
    assert!(db.save("sender", "one", b"meta", b"conflict").is_err());
    assert!(db.save("sender", "one", b"conflict", &bytes).is_err());
    assert_eq!(db.load("sender", "one").unwrap().1, bytes);
}

fn pragma(db: &Store, name: &str) -> i64 {
    db.0.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

#[test]
fn a_new_spool_is_incremental_and_shrinks_when_a_slot_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DB_NAME);
    let large = vec![3; 48 * CHUNK];
    let small = vec![9; CHUNK + 5];
    let mut db = Store::open(dir.path()).unwrap();
    assert_eq!(pragma(&db, "auto_vacuum"), 2, "auto_vacuum = INCREMENTAL");
    db.save("sender", "one", b"meta", &large).unwrap();
    let full = std::fs::metadata(&path).unwrap().len();
    assert!(full >= large.len() as u64);

    // A later revision of the same slot replaces the old blocks: the file follows it down.
    db.save("sender", "two", b"meta", &small).unwrap();
    assert_eq!(db.load("sender", "two").unwrap().1, small);
    let shrunk = std::fs::metadata(&path).unwrap().len();
    assert!(
        shrunk < full / 4,
        "spool kept {shrunk} of {full} bytes after the slot shrank"
    );
    // A resumable stream that restarts smaller frees its tail the same way.
    db.start("replica", "a", b"m", &hash(&large), large.len())
        .unwrap();
    for (i, block) in large.chunks(CHUNK).enumerate() {
        db.append("replica", "a", i, block, &hash(block)).unwrap();
    }
    let streamed = std::fs::metadata(&path).unwrap().len();
    db.start("replica", "b", b"m", &hash(&small), small.len())
        .unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() < streamed / 2);
    assert!(pragma(&db, "freelist_count") * 20 <= pragma(&db, "page_count") + 20);
}

#[test]
fn a_legacy_spool_is_converted_once_and_keeps_its_slots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DB_NAME);
    let body = vec![6; 3 * CHUNK + 1];
    {
        let mut db = Store::open(dir.path()).unwrap();
        db.save("replica", "rev", b"meta", &body).unwrap();
    }
    {
        // What older builds left: auto_vacuum NONE and pages freed by earlier revisions.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE; VACUUM;
             CREATE TABLE junk (b BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
             INSERT INTO junk SELECT zeroblob(3500) FROM n;
             DROP TABLE junk;",
        )
        .unwrap();
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }
    let legacy = std::fs::metadata(&path).unwrap().len();
    let db = Store::open(dir.path()).unwrap();
    assert_eq!(pragma(&db, "auto_vacuum"), 2);
    assert_eq!(pragma(&db, "freelist_count"), 0);
    assert_eq!(db.load("replica", "rev").unwrap(), (b"meta".to_vec(), body));
    assert!(std::fs::metadata(&path).unwrap().len() + 250 * 4096 <= legacy);
}

#[test]
fn clear_and_conditional_clear_reclaim_sender_slot_and_preserve_other_slots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DB_NAME);
    assert!(!Store::exists(dir.path()));
    let large = vec![5; 64 * CHUNK];
    let replica = vec![9; CHUNK + 17];
    let mut db = Store::open(dir.path()).unwrap();
    assert!(Store::exists(dir.path()));
    db.save("sender", "op-1", b"meta", &large).unwrap();
    db.save("replica", "rep-1", b"meta", &replica).unwrap();
    let full = std::fs::metadata(&path).unwrap().len();
    assert!(full >= large.len() as u64);

    // Keeping matching op leaves sender untouched and returns Kept.
    assert_eq!(
        db.clear_if_not_op("sender", Some("op-1")).unwrap(),
        ClearOutcome::Kept
    );
    assert_eq!(db.load("sender", "op-1").unwrap().1, large);

    // Mismatched expected_op also keeps sender untouched.
    assert_eq!(
        db.clear_if_op("sender", "op-other").unwrap(),
        ClearOutcome::Kept
    );
    assert_eq!(db.load("sender", "op-1").unwrap().1, large);

    // Matching expected_op clears sender, shrinks the file via incremental reclaim, and keeps replica.
    assert_eq!(
        db.clear_if_op("sender", "op-1").unwrap(),
        ClearOutcome::Cleared
    );
    assert!(db.meta("sender", "op-1").unwrap().is_none());
    assert_eq!(db.load("replica", "rep-1").unwrap().1, replica);
    let shrunk = std::fs::metadata(&path).unwrap().len();
    assert!(
        shrunk < full / 4,
        "expected spool to shrink below 25% of {full}, got {shrunk}"
    );

    // Second clear reports Absent with zero writes.
    assert_eq!(
        db.clear_if_not_op("sender", None).unwrap(),
        ClearOutcome::Absent
    );
    assert!(!db.clear("sender").unwrap());

    // Saving again and clearing with clear_if_not_op(different) clears and shrinks again.
    db.save("sender", "op-2", b"meta", &large).unwrap();
    assert_eq!(
        db.clear_if_not_op("sender", Some("op-3")).unwrap(),
        ClearOutcome::Cleared
    );
    assert!(std::fs::metadata(&path).unwrap().len() < full / 4);
    assert_eq!(db.load("replica", "rep-1").unwrap().1, replica);
}

#[test]
fn wal_mode_restores_full_sync_after_non_final_chunks_and_checkpoints_on_completion() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let mode: String =
        db.0.pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    assert_eq!(pragma(&db, "synchronous"), 2, "FULL default");
    assert_eq!(pragma(&db, "fullfsync"), 1, "fullfsync=ON default");

    let body = vec![0x5a; 3 * CHUNK + 17];
    db.start("replica", "op1", b"meta", &hash(&body), body.len())
        .unwrap();
    for (i, chunk) in body.chunks(CHUNK).enumerate() {
        db.append("replica", "op1", i, chunk, &hash(chunk)).unwrap();
        // After every chunk (non-final and final), FULL + fullfsync=ON is restored.
        assert_eq!(pragma(&db, "synchronous"), 2);
        assert_eq!(pragma(&db, "fullfsync"), 1);
    }
    // Final chunk ran a checked TRUNCATE checkpoint, so -wal is empty and main DB is durable.
    let wal_path = dir.path().join(format!("{DB_NAME}-wal"));
    if wal_path.exists() {
        assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
    }
    drop(db);
    // Reopening after removing -shm still recovers the complete verified archive.
    let _ = std::fs::remove_file(dir.path().join(format!("{DB_NAME}-shm")));
    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(
        reopened.load("replica", "op1").unwrap(),
        (b"meta".to_vec(), body)
    );
}
