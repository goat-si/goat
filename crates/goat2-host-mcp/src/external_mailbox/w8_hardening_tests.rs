use super::*;

#[test]
fn p2_3a_idempotency_rows_stay_bounded_after_500_unique_client_request_ids() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(MAILBOX_DB_FILENAME);
    let store = ExternalMailboxStore::open(&db_path).unwrap();
    let now = 1_796_000_000_000_i64;

    let reg = store
        .register("tok_idem_prune", Some("prune"), None, None, now)
        .unwrap();
    store.grant_reply("thr_prune", &reg.peer_id, now).unwrap();

    for i in 1..=500u64 {
        let sent = store
            .send(
                &reg.peer_id,
                "thr_prune",
                "local",
                MailboxMessageKind::Progress,
                &format!("payload-{i}"),
                None,
                Some(&format!("crid-{i}")),
                Some(&["thr_prune".to_owned()]),
                now + i as i64,
            )
            .unwrap();
        assert_eq!(sent.seq, i);
        assert!(!sent.deduplicated);
    }

    // Most recent key must still deduplicate.
    let dup = store
        .send(
            &reg.peer_id,
            "thr_prune",
            "local",
            MailboxMessageKind::Progress,
            "payload-500",
            None,
            Some("crid-500"),
            Some(&["thr_prune".to_owned()]),
            now + 600,
        )
        .unwrap();
    assert!(dup.deduplicated);
    assert_eq!(dup.seq, 500);

    let idem_count: i64 = {
        let conn = store.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM external_mailbox_idempotency WHERE peer_id = ?1",
            params![&reg.peer_id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(
        (idem_count as usize) <= MAILBOX_MAX_MESSAGES,
        "expected external_mailbox_idempotency to stay <= {MAILBOX_MAX_MESSAGES} rows after 500 sends, got {idem_count}"
    );
}

#[test]
fn p2_4a_sqlite_refuses_symlinks_hardens_0600_and_sets_wal_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(MAILBOX_DB_FILENAME);
    let store = ExternalMailboxStore::open(&db_path).unwrap();
    let now = 1_796_000_000_000_i64;
    // Write once so WAL and SHM sidecars are materialized on disk.
    let _ = store
        .register("tok_hard", Some("hard"), None, None, now)
        .unwrap();

    {
        let conn = store.conn.lock().unwrap();
        let auto_vacuum: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "expected PRAGMA auto_vacuum = INCREMENTAL (2), got {auto_vacuum}"
        );
        let journal_size_limit: i64 = conn
            .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
            .unwrap();
        assert_eq!(
            journal_size_limit, 67_108_864,
            "expected PRAGMA journal_size_limit = 67108864, got {journal_size_limit}"
        );
        let journal_mode: String = conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for suffix in ["", "-wal", "-shm"] {
            let mut os = db_path.as_os_str().to_os_string();
            os.push(suffix);
            let p = std::path::PathBuf::from(os);
            assert!(
                p.exists(),
                "expected SQLite file {} to exist after WAL write",
                p.display()
            );
            let mode = std::fs::symlink_metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode,
                0o600,
                "expected {} permissions to be 0600, got {:04o}",
                p.display(),
                mode
            );
        }
    }
    drop(store);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // 1. Refuse symlink at .sqlite
        let sym_dir = tempfile::tempdir().unwrap();
        let real_target = sym_dir.path().join("target.sqlite");
        std::fs::write(&real_target, b"").unwrap();
        let sym_db = sym_dir.path().join(MAILBOX_DB_FILENAME);
        symlink(&real_target, &sym_db).unwrap();
        assert!(
            ExternalMailboxStore::open(&sym_db).is_err(),
            "ExternalMailboxStore::open must refuse a symlinked .sqlite path"
        );

        // 2. Refuse symlink at -wal
        let wal_dir = tempfile::tempdir().unwrap();
        let wal_db = wal_dir.path().join(MAILBOX_DB_FILENAME);
        let wal_target = wal_dir.path().join("evil-wal");
        std::fs::write(&wal_target, b"").unwrap();
        let mut wal_os = wal_db.as_os_str().to_os_string();
        wal_os.push("-wal");
        symlink(&wal_target, std::path::PathBuf::from(wal_os)).unwrap();
        assert!(
            ExternalMailboxStore::open(&wal_db).is_err(),
            "ExternalMailboxStore::open must refuse a symlinked -wal sidecar"
        );

        // 3. Refuse symlink at -shm
        let shm_dir = tempfile::tempdir().unwrap();
        let shm_db = shm_dir.path().join(MAILBOX_DB_FILENAME);
        let shm_target = shm_dir.path().join("evil-shm");
        std::fs::write(&shm_target, b"").unwrap();
        let mut shm_os = shm_db.as_os_str().to_os_string();
        shm_os.push("-shm");
        symlink(&shm_target, std::path::PathBuf::from(shm_os)).unwrap();
        assert!(
            ExternalMailboxStore::open(&shm_db).is_err(),
            "ExternalMailboxStore::open must refuse a symlinked -shm sidecar"
        );

        // 4. Refuse broken (dangling) symlink at .sqlite
        let dangling_dir = tempfile::tempdir().unwrap();
        let dangling_db = dangling_dir.path().join(MAILBOX_DB_FILENAME);
        symlink(dangling_dir.path().join("does-not-exist"), &dangling_db).unwrap();
        assert!(
            ExternalMailboxStore::open(&dangling_db).is_err(),
            "ExternalMailboxStore::open must refuse a dangling symlink"
        );
    }

    // 5. Legacy DB with auto_vacuum = NONE (0) migrates cleanly to INCREMENTAL (2).
    let legacy_dir = tempfile::tempdir().unwrap();
    let legacy_db = legacy_dir.path().join(MAILBOX_DB_FILENAME);
    {
        let raw = Connection::open(&legacy_db).unwrap();
        raw.execute_batch(
            "PRAGMA auto_vacuum = NONE; CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);",
        )
        .unwrap();
        let before: i64 = raw
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(before, 0);
    }
    let migrated = ExternalMailboxStore::open(&legacy_db).unwrap();
    let after: i64 = {
        let conn = migrated.conn.lock().unwrap();
        conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        after, 2,
        "legacy DB with auto_vacuum=NONE must migrate to INCREMENTAL (2)"
    );
}

#[test]
fn p1_5b_watcher_dedup_global_cap_and_raii_drop() {
    let store = ExternalMailboxStore::open_in_memory().unwrap();
    let g1 = store
        .acquire_watcher("ext:tok:0123456789abcdef", "local", "thr_1", "in_1")
        .unwrap();
    assert_eq!(store.active_watcher_count(), 1);

    // Exact duplicate key must be rejected.
    assert_eq!(
        store
            .acquire_watcher("ext:tok:0123456789abcdef", "local", "thr_1", "in_1")
            .err(),
        Some(WatcherAcquireRejection::Duplicate)
    );
    assert_eq!(store.active_watcher_count(), 1);

    // Distinct host_key is allowed.
    let mut guards = vec![g1];
    for i in 1..MAX_ACTIVE_MAILBOX_WATCHERS {
        let g = store
            .acquire_watcher(
                "ext:tok:0123456789abcdef",
                format!("peer-{i}"),
                "thr_1",
                "in_1",
            )
            .expect("under cap");
        guards.push(g);
    }
    assert_eq!(store.active_watcher_count(), MAX_ACTIVE_MAILBOX_WATCHERS);

    // Cap exceeded -> CapacityReached.
    assert_eq!(
        store
            .acquire_watcher("ext:tok:0123456789abcdef", "peer-overflow", "thr_1", "in_1")
            .err(),
        Some(WatcherAcquireRejection::CapacityReached)
    );

    // Dropping one RAII guard frees a slot immediately.
    guards.pop();
    assert_eq!(
        store.active_watcher_count(),
        MAX_ACTIVE_MAILBOX_WATCHERS - 1
    );
    let replacement = store
        .acquire_watcher(
            "ext:tok:0123456789abcdef",
            "peer-after-drop",
            "thr_1",
            "in_1",
        )
        .expect("slot freed after RAII drop");
    assert_eq!(store.active_watcher_count(), MAX_ACTIVE_MAILBOX_WATCHERS);
    drop(replacement);
    drop(guards);
    assert_eq!(store.active_watcher_count(), 0);
}

#[test]
fn p2_3b_auto_reply_dedup_key_fixed_length_collision_safe_and_long_peer_host() {
    let long_host = "h".repeat(80);
    let k1 = auto_reply_dedup_key(
        &long_host,
        "thr_long_id_1234567890",
        "in_long_id_1234567890",
    );
    let k2 = auto_reply_dedup_key(
        &long_host,
        "thr_long_id_1234567890",
        "in_long_id_1234567890",
    );
    assert_eq!(k1, k2);
    assert_eq!(k1.len(), 43);
    assert!(k1.starts_with("auto_reply:"));
    assert!(k1.len() <= MAILBOX_MAX_CLIENT_REQUEST_ID_CHARS);

    // Null-delimited hashing avoids colon-boundary ambiguity collisions.
    assert_ne!(
        auto_reply_dedup_key("a:b", "c", "d"),
        auto_reply_dedup_key("a", "b:c", "d")
    );

    let store = ExternalMailboxStore::open_in_memory().unwrap();
    let now = 1_796_000_000_000_i64;
    let reg = store
        .register("tok_long_host", Some("long"), None, None, now)
        .unwrap();
    let first = store
        .send(
            &reg.peer_id,
            "thr_long_id_1234567890",
            &long_host,
            MailboxMessageKind::Reply,
            "hello from 80-char host",
            Some("in_long_id_1234567890"),
            Some(&k1),
            None,
            now + 10,
        )
        .unwrap();
    assert!(!first.deduplicated);
    let replay = store
        .send(
            &reg.peer_id,
            "thr_long_id_1234567890",
            &long_host,
            MailboxMessageKind::Reply,
            "hello from 80-char host",
            Some("in_long_id_1234567890"),
            Some(&k1),
            None,
            now + 20,
        )
        .unwrap();
    assert!(replay.deduplicated);
    assert_eq!(replay.seq, first.seq);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p2_4b_spawn_blocking_offloads_wait_and_read_async_without_stalling_tokio_workers() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let store = Arc::new(ExternalMailboxStore::open_in_memory().unwrap());
    let now = 1_796_000_000_000_i64;
    let reg = store
        .register("tok_offload", Some("offload"), None, None, now)
        .unwrap();
    store
        .send(
            &reg.peer_id,
            "thr_1",
            "local",
            MailboxMessageKind::Reply,
            "ready",
            None,
            None,
            None,
            now + 1,
        )
        .unwrap();

    // Hold the SQLite mutex from an OS thread for 250ms so any caller invoking SQLite on a
    // Tokio worker thread would stall that worker; spawn_blocking keeps Tokio workers free!
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let conn_for_blocker = store.conn.clone();
    let blocker = std::thread::spawn(move || {
        let _guard = conn_for_blocker.lock().unwrap();
        locked_tx.send(()).unwrap();
        // discipline-allow: test-fixed-sleep holds the SQLite lock for a bounded window after the locked handshake; nothing is read back after it
        std::thread::sleep(Duration::from_millis(250));
    });
    locked_rx.recv().unwrap();

    let ticks = Arc::new(AtomicUsize::new(0));
    let ticks_ref = ticks.clone();
    let ticker = tokio::spawn(async move {
        for _ in 0..5 {
            // discipline-allow: test-fixed-sleep the ticker measures Tokio worker liveness with short real ticks while the lock is held
            tokio::time::sleep(Duration::from_millis(10)).await;
            ticks_ref.fetch_add(1, Ordering::SeqCst);
        }
    });

    // Launch 2 concurrent wait/read_async calls equal to the total number of Tokio workers (2).
    // If SQLite ran synchronously on Tokio workers, both workers would block and `ticker`
    // would starve until the 250ms OS lock cleared!
    let s1 = store.clone();
    let s2 = store.clone();
    let p1 = reg.peer_id.clone();
    let t1 = reg.mailbox_token.clone();
    let p2 = reg.peer_id.clone();
    let t2 = reg.mailbox_token.clone();
    let f1 = tokio::spawn(async move {
        s1.wait(
            "tok_offload",
            &p1,
            &t1,
            0,
            Some(2_000),
            None,
            MAILBOX_PAGE_MAX_BYTES,
            move || now + 5,
        )
        .await
        .unwrap()
    });
    let f2 = tokio::spawn(async move {
        s2.read_async(
            "tok_offload".to_owned(),
            p2,
            t2,
            0,
            None,
            MAILBOX_PAGE_MAX_BYTES,
            now + 5,
        )
        .await
        .unwrap()
    });

    let tick_start = tokio::time::Instant::now();
    ticker.await.unwrap();
    let tick_elapsed = tick_start.elapsed();
    assert_eq!(ticks.load(Ordering::SeqCst), 5);
    assert!(
        tick_elapsed < Duration::from_millis(200),
        "Tokio workers stalled behind blocked SQLite mutex (ticker took {tick_elapsed:?})"
    );

    let (w_res, r_res) = tokio::join!(f1, f2);
    blocker.join().unwrap();
    assert_eq!(w_res.unwrap().status, "delivered");
    assert_eq!(r_res.unwrap().messages.len(), 1);
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "mailbox.sqlite",
        |dir| {
            ExternalMailboxStore::open(&dir.join("mailbox.sqlite")).unwrap();
        },
    );
}
