use super::*;

#[test]
fn sync_db_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = SyncDb::open(dir.path(), "dev-a", SyncLimits::default()).unwrap();

    let auto_vacuum: i64 = db
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    let autocheckpoint: i64 = db
        .conn
        .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
        .unwrap();
    assert_eq!(auto_vacuum, 2, "expected auto_vacuum = INCREMENTAL (2)");
    assert_eq!(autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64);

    let body = "y".repeat(8192);
    for i in 0..32u64 {
        db.append_local_op(
            &format!("notes/n-{i}.md"),
            MemoryOpKind::Put,
            None,
            Some(body.clone()),
            None,
            None,
            1_700_000_000_000 + i,
        )
        .unwrap();
    }

    // Delete rows to populate freelist pages, then prove one incremental_vacuum call frees > 1 page.
    db.conn.execute("DELETE FROM sync_ops", []).unwrap();
    let freelist_before: i64 = db
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    db.run_incremental_vacuum_with_checkpoint(true).unwrap();

    let freelist_after: i64 = db
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let wal_path = dir.path().join(".sync/sync.sqlite-wal");
    if wal_path.exists() {
        assert_eq!(
            std::fs::metadata(&wal_path).unwrap().len(),
            0,
            "expected sync WAL to be truncated to 0 bytes after checkpoint"
        );
    }
}

#[test]
fn gc_acked_ops_never_advances_floor_past_actually_deleted_seq() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = SyncDb::open(dir.path(), "dev-b", SyncLimits::default()).unwrap();

    // Store relay op (dev-a, seq=1) on dev-b.
    let relay_op = MemorySyncOp {
        op_id: "dev-a:1".to_owned(),
        origin: "dev-a".to_owned(),
        seq: 1,
        hlc: MemoryHlc { ms: 1000, c: 0 },
        path: "projects/alpha.md".to_owned(),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: Some("# Alpha\n".to_owned()),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    };
    db.store_relay_op(&relay_op, 1000).unwrap();
    db.advance_version_vector("dev-a", 1).unwrap();

    // Peer dev-a reconnects advertising {dev-a: 5} (ops 2..=5 not yet received by dev-b!).
    let mut peer_vec = MemoryVersionVector::default();
    peer_vec.entries.insert("dev-a".to_owned(), 5);
    let gc = db
        .record_peer_ack("dev-a", None, None, &peer_vec, 2000)
        .unwrap();
    assert_eq!(gc.ack_deleted_ops, 1);

    // Floor MUST be 1 (the max seq actually deleted), NEVER 5!
    assert_eq!(db.floor_vector().unwrap().get("dev-a"), 1);
}

#[test]
fn failed_dials_do_not_pin_sync_gc_past_peer_live_window() {
    let dir = tempfile::tempdir().unwrap();
    let limits = SyncLimits {
        peer_live_window_secs: 60,
        ..SyncLimits::default()
    };
    let mut db = SyncDb::open(dir.path(), "dev-home", limits).unwrap();
    let (t0, t1) = (1_700_000_000_000u64, 1_700_000_120_000u64);
    db.append_local_op(
        "concepts/a.md",
        MemoryOpKind::Put,
        None,
        Some("a".into()),
        None,
        None,
        t0,
    )
    .unwrap();
    let mut v1 = MemoryVersionVector::default();
    v1.entries.insert("dev-home".into(), 1);
    db.record_peer_ack("peer-dead", None, None, &v1, t0)
        .unwrap();
    db.record_peer_ack("peer-live", None, None, &v1, t0)
        .unwrap();
    db.append_local_op(
        "concepts/b.md",
        MemoryOpKind::Put,
        None,
        Some("b".into()),
        None,
        None,
        t1,
    )
    .unwrap();
    db.upsert_peer_status(
        "peer-dead",
        None,
        None,
        MemorySyncPeerState::Connecting,
        t1,
        None,
    )
    .unwrap();
    db.upsert_peer_status(
        "peer-dead",
        None,
        None,
        MemorySyncPeerState::Error,
        t1 + 1_000,
        Some("err"),
    )
    .unwrap();
    let mut v2 = MemoryVersionVector::default();
    v2.entries.insert("dev-home".into(), 2);
    let gc = db
        .record_peer_ack("peer-live", None, None, &v2, t1 + 2_000)
        .unwrap();
    assert_eq!(
        gc.ack_deleted_ops, 1,
        "stale failing peer must not pin sync_ops GC"
    );
}
