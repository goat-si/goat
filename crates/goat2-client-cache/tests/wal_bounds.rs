//! The persisted WAL stays bounded: it is truncated once it passes `journal_size_limit`, on quiesce and on
//! `trim_memory`, and a write that changes nothing adds no WAL frames. On a real iPhone the cache file was 4.38 MB
//! with a 234.19 MB `-wal` beside it.

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_client_cache::{
    CacheConfig, CacheWrite, ClientCache, QuiesceOutcome, ReadClass, WriteClass,
};
use support::{append, baseline};

const SMALL_LIMIT: i64 = 64 * 1024;

fn wal_path(db: &Path) -> PathBuf {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn wal_bytes(db: &Path) -> u64 {
    std::fs::metadata(wal_path(db)).map_or(0, |meta| meta.len())
}

/// Polls the `-wal` size until it is at most `limit`, failing after 10 s.
fn wait_for_wal_at_most(db: &Path, limit: u64, after: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while wal_bytes(db) > limit {
        assert!(
            Instant::now() < deadline,
            "the -wal is still {} bytes after {after} (limit {limit})",
            wal_bytes(db)
        );
        std::thread::yield_now();
    }
}

fn open_with_limit(limit: i64) -> (tempfile::TempDir, PathBuf, ClientCache) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let config = CacheConfig {
        journal_size_limit_bytes: limit,
        ..CacheConfig::default()
    };
    let cache = ClientCache::open(&db, 1, config).expect("open cache");
    (dir, db, cache)
}

fn big_baseline(scope: &str, seq: u64, fill: u8) -> CacheWrite {
    CacheWrite::ReplaceBaseline {
        scope: scope.into(),
        seq,
        payload: vec![fill; 32 * 1024],
    }
}

#[test]
fn wal_past_the_limit_is_truncated_between_writes() {
    let (_dir, db, cache) = open_with_limit(SMALL_LIMIT);
    let mut peak = 0;
    for i in 0..40u64 {
        cache
            .write(
                1,
                WriteClass::Essential,
                big_baseline(&format!("s{i}"), i, i as u8),
            )
            .expect("write");
        peak = peak.max(wal_bytes(&db));
    }
    // The writer checkpoints right after it replies to the last write: wait for it (bounded).
    wait_for_wal_at_most(
        &db,
        SMALL_LIMIT as u64,
        &format!("40 commits (peak {peak})"),
    );
    // Nothing was lost by the truncation.
    for i in 0..40u64 {
        let snap = cache
            .load_scope(1, ReadClass::Required, &format!("s{i}"))
            .expect("read")
            .value
            .expect("scope");
        assert_eq!(snap.baseline, vec![i as u8; 32 * 1024]);
    }
}

#[test]
fn quiesce_leaves_an_empty_wal() {
    let (_dir, db, cache) = open_with_limit(4 * 1024 * 1024);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    for i in 0..20u64 {
        cache
            .write(1, WriteClass::Essential, append("s", i, &["payload"]))
            .expect("append");
    }
    // Readers were used: quiesce closes them before the checkpoint, so nothing pins the WAL.
    cache.load_scope(1, ReadClass::Required, "s").expect("read");
    assert!(wal_bytes(&db) > 0, "the writes went to the WAL");
    let report = cache.quiesce_and_close(1, 5_000);
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    let checkpoint = report.checkpoint.expect("checkpoint ran");
    assert!(checkpoint.complete, "{checkpoint:?}");
    assert_eq!(wal_bytes(&db), 0, "quiesce truncates the persisted WAL");
    assert_eq!(report.open_connections_after, 0);
}

#[test]
fn rewriting_an_identical_baseline_adds_no_wal_frames() {
    let (_dir, db, cache) = open_with_limit(4 * 1024 * 1024);
    cache
        .write(1, WriteClass::Essential, big_baseline("s", 7, 1))
        .expect("first save");
    let before = wal_bytes(&db);
    for _ in 0..5 {
        cache
            .write(1, WriteClass::Optional, big_baseline("s", 7, 1))
            .expect("same save again");
    }
    assert_eq!(
        wal_bytes(&db),
        before,
        "an unchanged baseline must not be written again"
    );
    // A changed payload or seq is still written.
    cache
        .write(1, WriteClass::Optional, big_baseline("s", 7, 2))
        .expect("changed payload");
    assert!(wal_bytes(&db) > before);
    let snap = cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert_eq!(
        (snap.baseline_seq, snap.cursor_seq, snap.baseline[0]),
        (7, 7, 2)
    );
    // Deltas after the baseline make the same baseline a real change again (it drops them).
    cache
        .write(1, WriteClass::Essential, append("s", 7, &["d"]))
        .expect("delta");
    cache
        .write(1, WriteClass::Essential, big_baseline("s", 7, 2))
        .expect("baseline drops the delta");
    let snap = cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("read")
        .value
        .expect("scope");
    assert!(snap.deltas.is_empty());
    assert_eq!(snap.cursor_seq, 7);
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn a_pinned_reader_never_stalls_writes_and_the_wal_shrinks_once_it_lets_go() {
    let (_dir, db, cache) = open_with_limit(SMALL_LIMIT);
    cache
        .write(1, WriteClass::Essential, big_baseline("seed", 0, 0))
        .expect("seed");
    // Another connection (another process in the app group) holds a read transaction open.
    let pin = rusqlite::Connection::open(&db).expect("pin connection");
    pin.execute_batch("BEGIN").expect("begin");
    let _: i64 = pin
        .query_row("SELECT COUNT(*) FROM scopes", [], |row| row.get(0))
        .expect("pin the snapshot");
    for i in 0..10u64 {
        let started = Instant::now();
        cache
            .write(
                1,
                WriteClass::Essential,
                big_baseline(&format!("p{i}"), i, 3),
            )
            .expect("write while pinned");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a write waited {:?} behind the pinned reader",
            started.elapsed()
        );
    }
    assert!(
        wal_bytes(&db) > SMALL_LIMIT as u64,
        "the pin keeps the WAL from resetting"
    );
    pin.execute_batch("COMMIT").expect("release");
    drop(pin);
    cache
        .write(1, WriteClass::Essential, big_baseline("after", 1, 4))
        .expect("write after release");
    // The writer checkpoints right after it replies: wait for it (bounded).
    wait_for_wal_at_most(&db, SMALL_LIMIT as u64, "the pin let go");
    // The file is cut inside the checkpoint, before the writer counts the truncation: wait for the count too.
    let deadline = Instant::now() + Duration::from_secs(10);
    while cache.stats().wal_truncations == 0 {
        if Instant::now() >= deadline {
            panic!("no truncation counted within 10 s");
        }
        std::thread::yield_now();
    }
}

#[test]
fn trim_memory_closes_idle_readers_and_empties_the_wal() {
    let (_dir, db, cache) = open_with_limit(4 * 1024 * 1024);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    for i in 0..20u64 {
        cache
            .write(1, WriteClass::Essential, append("s", i, &["payload"]))
            .expect("append");
    }
    cache.load_scope(1, ReadClass::Required, "s").expect("read");
    assert_eq!(
        cache.open_connection_count(),
        2,
        "writer plus one idle reader"
    );
    let before = wal_bytes(&db);
    assert!(before > 0);

    let report = cache.trim_memory();
    assert!(report.ran);
    assert_eq!(report.closed_readers, 1);
    assert_eq!(report.wal_bytes_before, before);
    assert_eq!(report.wal_bytes_after, 0);
    assert!(report.checkpoint.expect("checkpoint").complete);
    assert_eq!(wal_bytes(&db), 0);
    assert_eq!(
        cache.open_connection_count(),
        1,
        "only the writer stays open"
    );
    let stats = cache.stats();
    assert_eq!(stats.wal_bytes, 0);
    assert!(stats.wal_truncations >= 1);

    // Reads reopen a reader; the data is intact.
    let snap = cache
        .load_scope(1, ReadClass::Required, "s")
        .expect("read after trim")
        .value
        .expect("scope");
    assert_eq!(snap.cursor_seq, 20);
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn trim_memory_hands_free_pages_back_on_a_new_file() {
    let (_dir, db, cache) = open_with_limit(4 * 1024 * 1024);
    for i in 0..20u64 {
        cache
            .write(
                1,
                WriteClass::Essential,
                big_baseline(&format!("s{i}"), i, 5),
            )
            .expect("write");
    }
    for i in 0..20u64 {
        cache
            .write(
                1,
                WriteClass::Essential,
                CacheWrite::RemoveScope {
                    scope: format!("s{i}"),
                },
            )
            .expect("remove");
    }
    let report = cache.trim_memory();
    assert!(report.ran);
    assert!(report.vacuumed_pages > 100, "{report:?}");
    let probe = rusqlite::Connection::open(&db).expect("probe");
    let free: i64 = probe
        .query_row("PRAGMA freelist_count", [], |row| row.get(0))
        .expect("freelist");
    assert_eq!(free, 0);
}

#[test]
fn trim_memory_never_opens_a_quiescent_cache() {
    let (_dir, _db, cache) = open_with_limit(4 * 1024 * 1024);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    assert_eq!(
        cache.quiesce_and_close(1, 1_000).outcome,
        QuiesceOutcome::Closed
    );
    let report = cache.trim_memory();
    assert!(!report.ran);
    assert_eq!(cache.open_connection_count(), 0);
}

#[test]
fn a_pinned_reader_is_counted_as_an_incomplete_checkpoint() {
    let (_dir, db, cache) = open_with_limit(SMALL_LIMIT);
    cache
        .write(1, WriteClass::Essential, big_baseline("seed", 0, 0))
        .expect("seed");
    let pin = rusqlite::Connection::open(&db).expect("pin connection");
    pin.execute_batch("BEGIN").expect("begin");
    let _: i64 = pin
        .query_row("SELECT COUNT(*) FROM scopes", [], |row| row.get(0))
        .expect("pin the snapshot");
    for i in 0..4u64 {
        cache
            .write(
                1,
                WriteClass::Essential,
                big_baseline(&format!("p{i}"), i, 3),
            )
            .expect("write while pinned");
    }
    assert!(cache.stats().incomplete_checkpoints > 0);
}

#[test]
fn reopening_while_another_process_holds_the_write_lock_still_reads() {
    let (_dir, db, cache) = open_with_limit(4 * 1024 * 1024);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0, "b"))
        .expect("baseline");
    assert_eq!(
        cache.quiesce_and_close(1, 1_000).outcome,
        QuiesceOutcome::Closed
    );
    // Another process takes the write lock while this one is in the background.
    let other = rusqlite::Connection::open(&db).expect("other process");
    other
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold the write lock");
    assert_eq!(
        cache.resume_writes(2),
        goat2_client_cache::LifecycleOutcome::Applied
    );
    // Reopening (writer connection, schema check, pragmas) must not need the write lock: the read still works.
    let snap = cache
        .load_scope(2, ReadClass::Required, "s")
        .expect("read while another process writes")
        .value
        .expect("scope");
    assert_eq!(snap.baseline, b"b");
    other.execute_batch("ROLLBACK").expect("release");
}
