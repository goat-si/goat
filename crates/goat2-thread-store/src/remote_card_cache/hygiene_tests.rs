// discipline-allow: test-no-duplicate-sibling-file -- remote_card_cache/tests.rs is already 791 lines; keeping SQLite maintenance tests separate stays under the 1000-line Rust cap
use super::*;

#[test]
fn new_cache_enables_incremental_vacuum_and_limits_journal() {
    let dir = tempfile::tempdir().unwrap();
    let cache = RemoteCardCache::open(dir.path().join("cache.sqlite")).unwrap();
    let vacuum: i64 = cache
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    let limit: i64 = cache
        .conn
        .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
        .unwrap();
    assert_eq!(vacuum, 2);
    assert_eq!(limit, 33_554_432);
}

#[test]
fn maintenance_reclaims_pages_and_truncates_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let mut cache = RemoteCardCache::open(&path).unwrap();
    cache.conn.execute_batch("CREATE TABLE waste(data BLOB); INSERT INTO waste SELECT zeroblob(1000000); DELETE FROM waste;").unwrap();
    let before: i64 = cache
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert!(before > 0);
    assert!(
        std::fs::metadata(path.with_extension("sqlite-wal"))
            .unwrap()
            .len()
            > 32768
    );
    assert!(
        before <= 256,
        "one maintenance pass frees up to 256 pages: {before}"
    );
    // One write runs one maintenance pass (every write in tests): it frees every free page, not one per pass.
    cache
        .apply_delta("node", "gen", "epoch", 0, &[], &[])
        .unwrap();
    let after: i64 = cache
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert_eq!(after, 0, "freelist {before} -> {after}");
    assert!(
        std::fs::metadata(path.with_extension("sqlite-wal"))
            .unwrap()
            .len()
            <= 32768
    );
}

#[test]
fn a_pinned_reader_never_stalls_peer_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let mut cache = RemoteCardCache::open(&path).unwrap();
    cache
        .apply_delta("node", "gen", "epoch", 0, &[], &[])
        .unwrap();
    // Another connection (a reader in this process or another) holds a read transaction open.
    let pin = Connection::open(&path).unwrap();
    pin.execute_batch("BEGIN").unwrap();
    let _: i64 = pin
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
        .unwrap();
    for seq in 1..4 {
        let started = std::time::Instant::now();
        cache
            .apply_delta("node", "gen", "epoch", seq, &[], &[])
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "delta {seq} waited {:?} for the pinned reader",
            started.elapsed()
        );
    }
    pin.execute_batch("COMMIT").unwrap();
}

#[test]
fn peer_change_rolls_back_when_eviction_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = RemoteCardCache::open(dir.path().join("cache.sqlite")).unwrap();
    cache
        .apply_delta("node", "gen", "epoch", 1, &[], &[])
        .unwrap();
    cache.conn.execute_batch("CREATE TRIGGER reject_eviction BEFORE DELETE ON remote_cards BEGIN SELECT RAISE(ABORT, 'eviction failed'); END; INSERT INTO remote_cards(node_id, thread_id, status, updated_at_ms, card_seq, pinned, card_json) VALUES ('node', 'card', 'idle', 0, 1, 0, '{}');").unwrap();
    let result = cache.apply_peer_delta("node", "gen", "epoch", 2, &[], &[], "new", 0);
    assert!(result.is_err());
    assert_eq!(
        cache
            .load_machine_cursor("node")
            .unwrap()
            .unwrap()
            .remote_seq,
        1
    );
}

#[test]
fn new_cache_uses_synchronous_normal() {
    let dir = tempfile::tempdir().unwrap();
    let cache = RemoteCardCache::open(dir.path().join("cache.sqlite")).unwrap();
    let sync_mode: i64 = cache
        .conn
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    assert_eq!(
        sync_mode, 1,
        "WAL cache should use synchronous = NORMAL (1)"
    );
}

#[test]
fn legacy_auto_vacuum_none_converts_to_incremental_on_write_and_reclaims_space() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.sqlite");
    {
        let mut cache = RemoteCardCache::open(&path).unwrap();
        cache
            .apply_delta("node", "gen", "epoch", 1, &[], &[])
            .unwrap();
    }
    // Rewrite into legacy auto_vacuum = NONE with a large freelist.
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE;
             VACUUM;
             CREATE TABLE waste(data BLOB);
             INSERT INTO waste SELECT zeroblob(1500000);
             DROP TABLE waste;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
        let free: i64 = conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(free > 300, "expected legacy freelist > 300, got {free}");
    }
    let legacy_len = std::fs::metadata(&path).unwrap().len();

    // open() must NOT run a blocking VACUUM synchronously on startup.
    let mut cache = RemoteCardCache::open(&path).unwrap();
    let mode_after_open: i64 = cache
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(mode_after_open, 0, "open() must not VACUUM synchronously");

    // First write on the writer thread triggers conversion + WAL truncation.
    cache
        .apply_delta("node", "gen", "epoch", 2, &[], &[])
        .unwrap();
    let mode_after_write: i64 = cache
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(mode_after_write, 2, "expected auto_vacuum = INCREMENTAL");
    let free_after: i64 = cache
        .conn
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .unwrap();
    assert_eq!(free_after, 0);
    assert_eq!(
        cache
            .load_machine_cursor("node")
            .unwrap()
            .unwrap()
            .remote_seq,
        2
    );
    let shrunk_len = std::fs::metadata(&path).unwrap().len();
    assert!(
        shrunk_len + 250 * 4096 <= legacy_len,
        "expected file to shrink from {legacy_len}, got {shrunk_len}"
    );
}

#[test]
fn eviction_uses_eviction_tier_index_without_temp_btree() {
    let dir = tempfile::tempdir().unwrap();
    let cache = RemoteCardCache::open(dir.path().join("plan.sqlite")).unwrap();
    for sql in [
        "EXPLAIN QUERY PLAN SELECT thread_id FROM remote_cards \
         WHERE node_id = 'n' AND pinned = 0 AND eviction_tier = 0 \
         ORDER BY updated_at_ms ASC, thread_id DESC LIMIT 5",
        "EXPLAIN QUERY PLAN SELECT thread_id FROM remote_cards \
         WHERE node_id = 'n' AND pinned = 0 \
         ORDER BY eviction_tier ASC, updated_at_ms ASC, thread_id DESC LIMIT 5",
    ] {
        let mut stmt = cache.conn.prepare(sql).unwrap();
        let plans: Vec<String> = stmt
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let joined = plans.join(" | ");
        assert!(
            joined.contains("idx_remote_cards_evict"),
            "expected idx_remote_cards_evict in plan: {joined}"
        );
        assert!(
            !joined.contains("TEMP B-TREE"),
            "eviction query must not use TEMP B-TREE: {joined}"
        );
    }
}

#[test]
fn legacy_schema_without_eviction_tier_backfills_correctly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy_schema.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA user_version = 1;
             CREATE TABLE remote_machines (
                 node_id TEXT PRIMARY KEY NOT NULL,
                 name TEXT,
                 generation TEXT,
                 remote_epoch TEXT NOT NULL,
                 remote_seq INTEGER NOT NULL,
                 local_seq INTEGER NOT NULL DEFAULT 0,
                 last_synced_at_ms INTEGER NOT NULL,
                 counts_json TEXT,
                 detached INTEGER NOT NULL DEFAULT 0,
                 detached_at_ms INTEGER,
                 tombstone_floor INTEGER
             );
             CREATE TABLE remote_cards (
                 node_id TEXT NOT NULL REFERENCES remote_machines(node_id) ON DELETE CASCADE,
                 thread_id TEXT NOT NULL,
                 status TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 card_seq INTEGER NOT NULL,
                 pinned INTEGER NOT NULL DEFAULT 0,
                 card_json TEXT NOT NULL,
                 PRIMARY KEY (node_id, thread_id)
             ) WITHOUT ROWID;
             CREATE TABLE remote_tombstones (
                 node_id TEXT NOT NULL REFERENCES remote_machines(node_id) ON DELETE CASCADE,
                 thread_id TEXT NOT NULL,
                 deleted_at_seq INTEGER NOT NULL,
                 deleted_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (node_id, thread_id)
             ) WITHOUT ROWID;
             INSERT INTO remote_machines(node_id, remote_epoch, remote_seq, last_synced_at_ms)
             VALUES ('n', 'e', 4, 100);
             INSERT INTO remote_cards VALUES ('n', 'quiet', 'idle', 1, 1, 0, '{}');
             INSERT INTO remote_cards VALUES ('n', 'active', 'running', 2, 2, 0, '{}');
             INSERT INTO remote_cards VALUES ('n', 'ask', 'idle', 3, 3, 0, '{\"openAsks\":1}');
             INSERT INTO remote_cards VALUES ('n', 'run_idle', 'idle', 4, 4, 0, '{\"activeRunId\":\"r1\"}');",
        )
        .unwrap();
    }
    let cache = RemoteCardCache::open(&path).unwrap();
    let tier = |id: &str| -> i64 {
        cache
            .conn
            .query_row(
                "SELECT eviction_tier FROM remote_cards WHERE node_id = 'n' AND thread_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(tier("quiet"), 0);
    assert_eq!(tier("active"), 1);
    assert_eq!(tier("run_idle"), 1);
    assert_eq!(tier("ask"), 2);
}

#[test]
fn pinned_reader_does_not_stall_legacy_auto_vacuum_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy_pin.sqlite");
    {
        let mut cache = RemoteCardCache::open(&path).unwrap();
        cache
            .apply_delta("node", "gen", "epoch", 1, &[], &[])
            .unwrap();
    }
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;")
            .unwrap();
    }
    let mut cache = RemoteCardCache::open(&path).unwrap();
    let pin = Connection::open(&path).unwrap();
    pin.execute_batch("BEGIN").unwrap();
    let _: i64 = pin
        .query_row("SELECT COUNT(*) FROM remote_machines", [], |r| r.get(0))
        .unwrap();

    let started = std::time::Instant::now();
    cache
        .apply_delta("node", "gen", "epoch", 2, &[], &[])
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "pinned reader stalled legacy conversion for {:?}",
        started.elapsed()
    );
    pin.execute_batch("COMMIT").unwrap();
    drop(pin);

    cache
        .apply_delta("node", "gen", "epoch", 3, &[], &[])
        .unwrap();
    let mode: i64 = cache
        .conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, 2, "conversion should succeed once reader releases");
}
