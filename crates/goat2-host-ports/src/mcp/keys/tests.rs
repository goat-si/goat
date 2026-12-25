use super::*;
use crate::api::ErrorCode;
use serde_json::json;

fn key(id: &str) -> Key {
    ("thread".into(), "thread.start".into(), id.into())
}

/// A domain like the ones P5-K and P5-M add: its own table, its own expiry.
struct TestDomain;

impl KeyDomain for TestDomain {
    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS test_receipts (
                key TEXT PRIMARY KEY, digest TEXT NOT NULL, state TEXT NOT NULL,
                expires_at INTEGER NOT NULL)"
    }
    fn prune(&self, db: &Connection, now_ms: i64) -> rusqlite::Result<usize> {
        db.execute(
            "DELETE FROM test_receipts WHERE state = 'done' AND expires_at <= ?1",
            params![now_ms],
        )
    }
}

static TEST_DOMAINS: &[&dyn KeyDomain] = &[&TestDomain];

/// A domain whose prune always fails (a row that fails its own checks).
struct BrokenDomain;

impl KeyDomain for BrokenDomain {
    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS broken_receipts (key TEXT PRIMARY KEY)"
    }
    fn prune(&self, _: &Connection, _: i64) -> rusqlite::Result<usize> {
        Err(rusqlite::Error::InvalidQuery)
    }
    fn name(&self) -> &'static str {
        "broken"
    }
}

static WITH_BROKEN: &[&dyn KeyDomain] = &[&BrokenDomain, &TestDomain];

/// P5-K merge-back review: one domain's failing prune neither stops the store from opening
/// nor the MCP keys and the other domains from being pruned.
#[test]
fn a_failing_domain_prune_keeps_the_store_open_and_the_others_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::open_with(dir.path(), 0, WITH_BROKEN).unwrap();
    let payload = json!({"a": 1});
    store
        .with_db(|db| {
            db.execute(
                "INSERT INTO test_receipts VALUES ('old', 'd', 'done', 10)",
                [],
            )
            .map(|_| ())
        })
        .unwrap();
    store.reserve(&key("k"), &payload, 0).unwrap();
    store
        .complete(&key("k"), &SurfaceResult::ok(json!({})), 0)
        .unwrap();
    assert_eq!(store.prune(KEY_LIFETIME_MS + 1).unwrap(), 2);
    drop(store);
    let reopened = KeyStore::open_with(dir.path(), KEY_LIFETIME_MS + 1, WITH_BROKEN);
    assert!(reopened.is_ok(), "the store still opens");
}

/// A domain gets its table at open, shares the connection, the salt (digests survive a
/// reopen) and the one prune pass, which keeps its open rows.
#[test]
fn a_domain_shares_the_file_the_salt_and_the_prune() {
    let dir = tempfile::tempdir().unwrap();
    let payload = json!({"b": 1, "a": "secret"});
    let first = KeyStore::open_with(dir.path(), 0, TEST_DOMAINS).unwrap();
    let digest = first.digest(&payload);
    first
        .with_db(|db| {
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO test_receipts VALUES ('old', ?1, 'done', 10), ('open', ?1, 'admitting', 10), ('new', ?1, 'done', 172800000)",
                params![digest],
            )?;
            tx.commit()
        })
        .unwrap();
    // An MCP key and the domain rows are pruned in one pass; the open row and the young
    // one stay.
    first.reserve(&key("k"), &payload, 0).unwrap();
    first
        .complete(&key("k"), &SurfaceResult::ok(json!({})), 0)
        .unwrap();
    assert_eq!(first.prune(KEY_LIFETIME_MS + 1).unwrap(), 2);
    drop(first);
    let reopened = KeyStore::open_with(dir.path(), 0, TEST_DOMAINS).unwrap();
    assert_eq!(
        reopened.digest(&json!({"a": "secret", "b": 1})),
        digest,
        "same salt, key order free"
    );
    let left: Vec<String> = reopened
        .with_db(|db| {
            let mut q = db.prepare("SELECT key FROM test_receipts ORDER BY key")?;
            q.query_map([], |r| r.get(0))?.collect()
        })
        .unwrap();
    assert_eq!(left, ["new", "open"]);
    assert_ne!(reopened.boot(), "", "a boot id per start");
}

/// P5-M review: a call that runs longer than the key lifetime is kept for a lifetime from
/// its completion, so a retry after it replays instead of running again.
#[test]
fn a_long_call_is_kept_a_lifetime_from_its_completion() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::open(dir.path(), 0).unwrap();
    let args = json!({"task": "long"});
    assert!(matches!(
        store.reserve(&key("long"), &args, 0).unwrap(),
        Found::Reserved
    ));
    let done_at = KEY_LIFETIME_MS + 60_000;
    store
        .complete(&key("long"), &SurfaceResult::ok(json!({"ran": 1})), done_at)
        .unwrap();
    // Past the reservation's day, within the completion's: still replayed (prune included).
    let later = done_at + 1;
    assert_eq!(store.prune(later).unwrap(), 0);
    assert!(matches!(
        store.reserve(&key("long"), &args, later).unwrap(),
        Found::Replay(_)
    ));
    // A day after the completion it expires as any completed key.
    assert_eq!(store.prune(done_at + KEY_LIFETIME_MS).unwrap(), 1);
    assert!(matches!(
        store
            .reserve(&key("long"), &args, done_at + KEY_LIFETIME_MS)
            .unwrap(),
        Found::Reserved
    ));
}

/// A domain settles the router's reservation inside its own transaction: it sees this
/// start's running row, completes it with its record, and a rolled-back transaction leaves
/// the key running (P5-M operations).
#[test]
fn a_domain_settles_the_key_in_its_own_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::open(dir.path(), 0).unwrap();
    let args = json!({"task": "op"});
    let k = key_for("thread", "operation.start", "a");
    assert!(matches!(
        store.reserve(&k, &args, 0).unwrap(),
        Found::Reserved
    ));
    // Rolled back: nothing changes.
    store
        .with_db(|db| {
            let tx = db.transaction()?;
            let state = store.state_in(&tx, &k)?.expect("reserved");
            assert_eq!((state.state.as_str(), state.this_boot), ("running", true));
            store.complete_in(&tx, &k, &SurfaceResult::ok(json!({"done": 1})), 5)?;
            tx.rollback()
        })
        .unwrap();
    let running = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
    assert_eq!(running.state, "running");
    // Committed: completed with the transaction's expiry, replayed on a retry.
    store
        .with_db(|db| {
            let tx = db.transaction()?;
            store.complete_in(&tx, &k, &SurfaceResult::ok(json!({"done": 1})), 5)?;
            tx.commit()
        })
        .unwrap();
    let done = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
    assert_eq!(
        (done.state.as_str(), done.expires_at),
        ("completed", 5 + KEY_LIFETIME_MS)
    );
    assert!(matches!(
        store.reserve(&k, &args, 6).unwrap(),
        Found::Replay(_)
    ));
    // An admitted answer replays in this start; after a restart its outcome is unknown.
    let adm = key_for("thread", "operation.start", "adm");
    store.reserve(&adm, &args, 0).unwrap();
    store
        .with_db(|db| store.admit_in(db, &adm, &SurfaceResult::ok(json!({"accepted": 1}))))
        .unwrap();
    assert!(matches!(
        store.reserve(&adm, &args, 0).unwrap(),
        Found::Replay(_)
    ));
    assert!(
        store
            .with_db(|db| store.admit_in(db, &adm, &SurfaceResult::ok(json!({}))))
            .is_err(),
        "only a running row is admitted"
    );
    // Settled rows are never overwritten or dropped by a later settlement.
    assert!(store.with_db(|db| store.release_in(db, &adm)).is_ok());
    assert_eq!(
        store
            .with_db(|db| store.state_in(db, &adm))
            .unwrap()
            .unwrap()
            .state,
        "admitted",
        "release keeps an admitted row"
    );
    assert!(
        store
            .with_db(|db| store.complete_in(db, &k, &SurfaceResult::ok(json!({})), 9))
            .is_err(),
        "a completed row is not completed again"
    );
    let reopened = KeyStore::open(dir.path(), 0).unwrap();
    assert!(matches!(
        reopened.reserve(&adm, &args, 0).unwrap(),
        Found::Unknown
    ));
    // A restarted domain marks the orphan unknown in its own transaction, once.
    assert!(
        reopened
            .with_db(|db| reopened.orphan_unknown_in(db, &adm))
            .unwrap()
    );
    assert_eq!(
        reopened
            .with_db(|db| reopened.state_in(db, &adm))
            .unwrap()
            .unwrap()
            .state,
        "unknown"
    );
    assert!(
        !reopened
            .with_db(|db| reopened.orphan_unknown_in(db, &adm))
            .unwrap()
    );
    // Unknown and release in a transaction act on this start's running row only.
    let u = key_for("thread", "operation.start", "u");
    store.reserve(&u, &args, 0).unwrap();
    store.with_db(|db| store.unknown_in(db, &u)).unwrap();
    assert!(matches!(
        store.reserve(&u, &args, 0).unwrap(),
        Found::Unknown
    ));
    let r = key_for("thread", "operation.start", "r");
    store.reserve(&r, &args, 0).unwrap();
    store.with_db(|db| store.release_in(db, &r)).unwrap();
    assert!(matches!(
        store.reserve(&r, &args, 0).unwrap(),
        Found::Reserved
    ));
}

#[test]
fn outcomes_replay_after_reopen_and_unfinished_calls_are_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let args = json!({"task": "secret-task-text", "clientRequestId": "a"});
    let refusal = SurfaceResult::err(ErrorCode::FailedPrecondition, "not_empty", "x", false);
    {
        let store = KeyStore::open(dir.path(), 0).unwrap();
        assert!(matches!(
            store.reserve(&key("a"), &args, 0).unwrap(),
            Found::Reserved
        ));
        store.complete(&key("a"), &refusal, 0).unwrap();
        // Reserved, never answered: the host "stops" mid-call.
        assert!(matches!(
            store.reserve(&key("b"), &args, 0).unwrap(),
            Found::Reserved
        ));
        assert!(matches!(
            store.reserve(&key("c"), &args, 0).unwrap(),
            Found::Reserved
        ));
        store.release(&key("c")).unwrap();
        let large = SurfaceResult::ok(json!("x".repeat(MAX_RESULT_BYTES)));
        assert!(matches!(
            store.reserve(&key("d"), &args, 0).unwrap(),
            Found::Reserved
        ));
        store.complete(&key("d"), &large, 0).unwrap();
    }
    let store = KeyStore::open(dir.path(), 1).unwrap();
    match store.reserve(&key("a"), &args, 1).unwrap() {
        Found::Replay(result) => assert_eq!(*result, refusal),
        _ => panic!("not replayed"),
    }
    assert!(matches!(
        store
            .reserve(&key("a"), &json!({"task": "other"}), 1)
            .unwrap(),
        Found::Mismatch
    ));
    assert!(matches!(
        store.reserve(&key("b"), &args, 1).unwrap(),
        Found::Unknown
    ));
    assert!(matches!(
        store.reserve(&key("c"), &args, 1).unwrap(),
        Found::Reserved
    ));
    assert!(matches!(
        store.reserve(&key("d"), &args, 1).unwrap(),
        Found::Unknown
    ));
    // Past the lifetime the key is free again.
    assert!(matches!(
        store
            .reserve(&key("a"), &args, KEY_LIFETIME_MS + 1)
            .unwrap(),
        Found::Reserved
    ));
}

/// Review P1: a call a stopped host never settled stays unknown past the key lifetime
/// (never run again); review P2: the same arguments in another key order replay.
#[test]
fn unsettled_rows_outlive_the_lifetime_and_key_order_does_not_matter() {
    let dir = tempfile::tempdir().unwrap();
    let ordered = json!({"a": 1, "b": {"x": 1, "y": [ {"p": 1, "q": 2} ]}});
    let reordered: Value =
        serde_json::from_str(r#"{"b": {"y": [ {"q": 2, "p": 1} ], "x": 1}, "a": 1}"#).unwrap();
    let ok = SurfaceResult::ok(json!({"done": true}));
    {
        let store = KeyStore::open(dir.path(), 0).unwrap();
        assert!(matches!(
            store.reserve(&key("run"), &ordered, 0).unwrap(),
            Found::Reserved
        ));
        assert!(matches!(
            store.reserve(&key("unsure"), &ordered, 0).unwrap(),
            Found::Reserved
        ));
        store.unknown(&key("unsure")).unwrap();
        assert!(matches!(
            store.reserve(&key("done"), &ordered, 0).unwrap(),
            Found::Reserved
        ));
        store.complete(&key("done"), &ok, 0).unwrap();
        // A completion whose running row is gone is not kept.
        assert!(store.complete(&key("never-reserved"), &ok, 0).is_err());
    }
    let later = KEY_LIFETIME_MS * 3;
    let store = KeyStore::open(dir.path(), later).unwrap();
    assert!(matches!(
        store.reserve(&key("run"), &ordered, later).unwrap(),
        Found::Unknown
    ));
    assert!(matches!(
        store.reserve(&key("unsure"), &ordered, later).unwrap(),
        Found::Unknown
    ));
    let fresh = tempfile::tempdir().unwrap();
    let store = KeyStore::open(fresh.path(), 0).unwrap();
    store.reserve(&key("o"), &ordered, 0).unwrap();
    store.complete(&key("o"), &ok, 0).unwrap();
    assert!(matches!(
        store.reserve(&key("o"), &reordered, 0).unwrap(),
        Found::Replay(_)
    ));
}

#[test]
fn the_file_is_private_and_holds_no_raw_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::open(dir.path(), 0).unwrap();
    let args = json!({"answer": "sk-VERY-SECRET-VALUE"});
    store.reserve(&key("s"), &args, 0).unwrap();
    store.release(&key("s")).unwrap();
    store.reserve(&key("t"), &args, 0).unwrap();
    // Checked while the store is open: SQLite may remove the -wal when the last connection
    // closes (review r4 P2).
    let wal = dir.path().join(DIR).join("mcp-keys.sqlite-wal");
    assert!(wal.exists(), "WAL mode keeps a -wal file while open");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&wal).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(store);
    let mut bytes = Vec::new();
    for name in [FILE, "mcp-keys.sqlite-wal"] {
        if let Ok(b) = std::fs::read(dir.path().join(DIR).join(name)) {
            bytes.extend(b);
        }
    }
    let hay = String::from_utf8_lossy(&bytes);
    assert!(
        !hay.contains("sk-VERY-SECRET-VALUE"),
        "raw arguments on disk"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::fs::metadata(dir.path().join(DIR))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(folder & 0o777, 0o700);
        let mode = std::fs::metadata(dir.path().join(DIR).join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        if let Ok(meta) = std::fs::metadata(dir.path().join("mcp-keys.sqlite-wal")) {
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }
    }
}

#[test]
fn mcp_keys_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::open(dir.path(), 0).unwrap();
    let db_path = dir.path().join(DIR).join(FILE);

    {
        let db = store.db.lock().expect("mcp keys");
        let auto_vacuum: i64 = db
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "expected mcp-keys.sqlite auto_vacuum = INCREMENTAL (2)"
        );
        let journal_mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        let autocheckpoint: i64 = db
            .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
            .unwrap();
        assert_eq!(autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64);
    }

    let payload = SurfaceResult::ok(json!({"blob": "k".repeat(8192)}));
    let args = json!({"op": "hygiene"});
    for i in 0..32 {
        let k = key(&format!("hygiene-{i}"));
        let ts = if i < 24 { 0 } else { 10 };
        assert!(matches!(
            store.reserve(&k, &args, ts).unwrap(),
            Found::Reserved
        ));
        store.complete(&k, &payload, ts).unwrap();
    }

    // Delete the 24 older completed keys directly to observe freelist reclamation cleanly.
    {
        let db = store.db.lock().expect("mcp keys");
        let deleted = db
            .execute(
                "DELETE FROM mcp_keys WHERE state = 'completed' AND expires_at <= ?1",
                params![KEY_LIFETIME_MS],
            )
            .unwrap();
        assert_eq!(deleted, 24);
    }

    let freelist_before: i64 = {
        let db = store.db.lock().expect("mcp keys");
        db.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    // Concurrent reader transaction must not block maintenance.
    {
        let reader = Connection::open(&db_path).unwrap();
        reader.execute_batch("BEGIN DEFERRED;").unwrap();
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM mcp_keys", [], |r| r.get(0))
            .unwrap();
        store.maintain(true);
        reader.execute_batch("COMMIT;").unwrap();
    }

    store.maintain(true);

    let freelist_after: i64 = {
        let db = store.db.lock().expect("mcp keys");
        db.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let wal_path = dir.path().join(DIR).join("mcp-keys.sqlite-wal");
    if wal_path.exists() {
        assert_eq!(
            std::fs::metadata(&wal_path).unwrap().len(),
            0,
            "expected mcp-keys.sqlite-wal to be truncated to 0 bytes after maintenance"
        );
    }

    // Remaining 8 keys still replay cleanly.
    for i in 24..32 {
        let k = key(&format!("hygiene-{i}"));
        assert!(matches!(
            store.reserve(&k, &args, KEY_LIFETIME_MS + 1).unwrap(),
            Found::Replay(_)
        ));
    }
}

#[test]
fn mcp_keys_migrates_legacy_auto_vacuum_none_to_incremental_and_preserves_records() {
    let dir = tempfile::tempdir().unwrap();
    let keys_dir = dir.path().join(DIR);
    let db_path = keys_dir.join(FILE);
    #[cfg(not(windows))]
    {
        private_dir(&keys_dir).unwrap();
        private_file(&db_path).unwrap();
    }
    // Windows: the folder and file as this host makes them (owner-only, exact descriptor).
    #[cfg(windows)]
    {
        use goat2_host_kit::owner_acl::{Kind, Pinned};
        let folder = Pinned::create(&keys_dir, Kind::Dir).unwrap();
        drop((Pinned::create(&db_path, Kind::File).unwrap(), folder));
    }

    let args = json!({"legacy": "keep-me"});
    let expected_outcome = SurfaceResult::ok(json!({"replayed": true}));
    let salt = vec![42u8; 32];
    let digest = {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(&salt);
        h.update(canonical(&args).to_string().as_bytes());
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    {
        let legacy = Connection::open(&db_path).unwrap();
        legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
                     CREATE TABLE mcp_keys (
                        thread_id TEXT NOT NULL,
                        path TEXT NOT NULL,
                        client_request_id TEXT NOT NULL,
                        args_digest TEXT NOT NULL,
                        state TEXT NOT NULL,
                        boot TEXT NOT NULL,
                        result TEXT,
                        expires_at INTEGER NOT NULL,
                        PRIMARY KEY (thread_id, path, client_request_id)
                     );",
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO meta (name, value) VALUES ('salt', ?1)",
                params![salt],
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO mcp_keys (thread_id, path, client_request_id, args_digest, state, boot, result, expires_at)
                     VALUES ('thread', 'thread.start', 'legacy-k', ?1, 'completed', 'old-boot', ?2, ?3)",
                params![
                    digest,
                    serde_json::to_string(&expected_outcome).unwrap(),
                    KEY_LIFETIME_MS * 2
                ],
            )
            .unwrap();
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }

    let store = KeyStore::open(dir.path(), 1).unwrap();
    {
        let db = store.db.lock().expect("mcp keys");
        let mode: i64 = db
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            mode, 2,
            "legacy mcp-keys.sqlite should migrate to INCREMENTAL (2)"
        );
    }
    match store.reserve(&key("legacy-k"), &args, 1).unwrap() {
        Found::Replay(res) => assert_eq!(*res, expected_outcome),
        _ => panic!("expected legacy completed MCP key to replay after migration"),
    }
}

/// A panic while the keys connection is locked must not turn every later keyed call into a panic:
/// the panicking holder's open transaction rolls back when its guard drops, and later calls work.
#[test]
fn a_poisoned_connection_lock_keeps_keyed_calls_working() {
    let dir = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(KeyStore::open(dir.path(), 0).unwrap());
    let holder = store.clone();
    let poisoned = std::thread::spawn(move || {
        let _ = holder.with_db(|db| -> rusqlite::Result<()> {
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO meta (name, value) VALUES ('poison-probe', x'01')",
                [],
            )?;
            panic!("poison the keys connection mid-transaction");
        });
    })
    .join();
    assert!(poisoned.is_err());
    assert!(store.db.is_poisoned());

    // The write the panicking holder never committed is gone, and no transaction is left open.
    let (probe_rows, autocommit) = store
        .with_db(|db| {
            let rows: i64 = db.query_row(
                "SELECT COUNT(*) FROM meta WHERE name = 'poison-probe'",
                [],
                |row| row.get(0),
            )?;
            Ok((rows, db.is_autocommit()))
        })
        .unwrap();
    assert_eq!(probe_rows, 0);
    assert!(autocommit);

    let args = json!({"title": "after a poisoned lock"});
    assert!(matches!(
        store.reserve(&key("poisoned-k"), &args, 1).unwrap(),
        Found::Reserved
    ));
    store.release(&key("poisoned-k")).unwrap();
    store.prune(2).unwrap();
    store.maintain(false);
}

/// A second connection that has the log open, as a backup tool or another process could: SQLite
/// then neither checkpoints nor removes the log when the store's own connection closes.
fn other_connection(data: &Path) -> Connection {
    let other = Connection::open(data.join(DIR).join(FILE)).unwrap();
    let _: i64 = other
        .query_row("SELECT COUNT(*) FROM mcp_keys", [], |r| r.get(0))
        .unwrap();
    other
}

fn wal_len(data: &Path) -> u64 {
    std::fs::metadata(data.join(DIR).join(format!("{FILE}-wal")))
        .unwrap()
        .len()
}

/// #7004: closing the store empties its log even when SQLite's own close would leave it, after a
/// panic that poisoned the lock too, and the outcomes stay.
#[test]
fn closing_the_store_empties_the_log() {
    for poison in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let args = json!({"title": "closed"});
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        store.reserve(&key("k"), &args, 0).unwrap();
        store
            .complete(&key("k"), &SurfaceResult::ok(json!({"ran": 1})), 0)
            .unwrap();
        if poison {
            let holder = store.clone();
            let panicked = std::thread::spawn(move || {
                let _ = holder.with_db(|_| -> rusqlite::Result<()> { panic!("poison the lock") });
            })
            .join();
            assert!(panicked.is_err() && store.db.is_poisoned());
        }
        let other = other_connection(dir.path());
        assert!(wal_len(dir.path()) > 0, "the outcome is in the log");
        drop(store);
        assert_eq!(wal_len(dir.path()), 0, "poison={poison}");
        drop(other);
        let reopened = KeyStore::open(dir.path(), 1).unwrap();
        assert!(matches!(
            reopened.reserve(&key("k"), &args, 1).unwrap(),
            Found::Replay(_)
        ));
    }
}

/// Closing never waits for another connection's read (the store's own busy timeout is 5 s), and
/// what could not be checkpointed is still there at the next open.
#[test]
fn closing_the_store_does_not_wait_for_a_reader() {
    let dir = tempfile::tempdir().unwrap();
    let args = json!({"title": "read"});
    let store = KeyStore::open(dir.path(), 0).unwrap();
    let reader = other_connection(dir.path());
    reader.execute_batch("BEGIN DEFERRED;").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM mcp_keys", [], |r| r.get(0))
        .unwrap();
    store.reserve(&key("k"), &args, 0).unwrap();
    let started = std::time::Instant::now();
    drop(store);
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS / 2),
        "closing waited {took:?}"
    );
    assert!(wal_len(dir.path()) > 0, "the reader still needs the log");
    reader.execute_batch("COMMIT;").unwrap();
    drop(reader);
    let reopened = KeyStore::open(dir.path(), 1).unwrap();
    assert!(matches!(
        reopened.reserve(&key("k"), &args, 1).unwrap(),
        Found::Unknown
    ));
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "mcp-keys.sqlite",
        |dir| {
            KeyStore::open(dir, 0).unwrap();
        },
    );
}
