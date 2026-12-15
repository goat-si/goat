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
