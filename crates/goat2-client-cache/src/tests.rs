//! Unit tests that need crate internals: the connection settings and the writer's in-transaction hook, which
//! parks the writer between two statements of one transaction so a test can land a lifecycle call there.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::config::DbConfig;

use crate::connection::{CountedConnection, Counters, Role, persist_wal_enabled};
use crate::{
    CacheConfig, CacheError, CacheWrite, ClientCache, Delta, LifecycleOutcome, Phase,
    QuiesceOutcome, ReadClass, WriteClass,
};

fn temp_cache(generation: u64) -> (tempfile::TempDir, ClientCache) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = ClientCache::open(
        dir.path().join("cache.sqlite"),
        generation,
        CacheConfig::default(),
    )
    .expect("open cache");
    (dir, cache)
}

fn baseline(scope: &str, seq: u64) -> CacheWrite {
    CacheWrite::ReplaceBaseline {
        scope: scope.into(),
        seq,
        payload: format!("base-{seq}").into_bytes(),
    }
}

fn append(scope: &str, from: u64, n: u64) -> CacheWrite {
    CacheWrite::AppendDeltas {
        scope: scope.into(),
        expected_cursor: from,
        deltas: (1..=n)
            .map(|i| Delta {
                seq: from + i,
                payload: format!("d-{}", from + i).into_bytes(),
            })
            .collect(),
    }
}

/// Parks the writer on the `nth` between-ops call of the next transactions until the test sends on the returned
/// release channel; `parked` receives once it is parked.
fn park_writer_at(cache: &ClientCache, nth: usize) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (parked_tx, parked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let mut calls = 0usize;
    cache.set_tx_hook(Some(Box::new(move || {
        calls += 1;
        if calls == nth {
            let _ = parked_tx.send(());
            let _ = release_rx.lock().map(|rx| rx.recv());
        }
    })));
    (parked_rx, release_tx)
}

const PARK_PROOF: Duration = Duration::from_secs(10);

/// Spins (yielding) until `done`, failing after PARK_PROOF instead of hanging.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + PARK_PROOF;
    while !done() {
        if std::time::Instant::now() >= deadline {
            panic!("never happened: {what}");
        }
        std::thread::yield_now();
    }
}

#[test]
fn every_connection_is_wal_persistent_without_close_checkpoint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.sqlite");
    let config = CacheConfig::default();
    let counters = Arc::new(Counters::default());
    let writer = CountedConnection::open(&path, Role::Writer, &config, &counters).expect("writer");
    crate::store::ensure_schema(writer.conn()).expect("schema");
    let reader = CountedConnection::open(&path, Role::Reader, &config, &counters).expect("reader");
    assert_eq!(counters.open.load(std::sync::atomic::Ordering::SeqCst), 2);
    for (name, conn) in [("writer", writer.conn()), ("reader", reader.conn())] {
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("journal_mode");
        assert_eq!(mode, "wal", "{name}");
        let locking: String = conn
            .query_row("PRAGMA locking_mode", [], |r| r.get(0))
            .expect("locking_mode");
        assert_eq!(locking, "normal", "{name}");
        let busy: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .expect("busy_timeout");
        assert_eq!(busy, 50, "{name}");
        assert!(
            persist_wal_enabled(conn),
            "{name}: SQLITE_FCNTL_PERSIST_WAL"
        );
        assert!(
            conn.db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)
                .expect("db_config"),
            "{name}: NO_CKPT_ON_CLOSE"
        );
        // Bounded memory and WAL on every connection: journal_size_limit is per connection in SQLite.
        let cache_size: i64 = conn
            .query_row("PRAGMA cache_size", [], |r| r.get(0))
            .expect("cache_size");
        assert_eq!(cache_size, -crate::connection::PAGE_CACHE_KIB, "{name}");
        let journal_limit: i64 = conn
            .query_row("PRAGMA journal_size_limit", [], |r| r.get(0))
            .expect("journal_size_limit");
        assert_eq!(journal_limit, config.journal_size_limit_bytes, "{name}");
        let mmap: i64 = conn
            .query_row("PRAGMA mmap_size", [], |r| r.get(0))
            .unwrap_or(0);
        assert_eq!(mmap, 0, "{name}");
        // SQLite PRAGMA auto_vacuum: 2 = INCREMENTAL (set before the schema of a new file).
        let auto_vacuum: i64 = conn
            .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
            .expect("auto_vacuum");
        assert_eq!(auto_vacuum, 2, "{name}");
    }
    let query_only: i64 = reader
        .conn()
        .query_row("PRAGMA query_only", [], |r| r.get(0))
        .expect("query_only");
    assert_eq!(query_only, 1);
    // No checkpoint inside COMMIT (it would run under the epoch gate): the writer checkpoints between writes.
    let autocheckpoint: i64 = writer
        .conn()
        .query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0))
        .expect("wal_autocheckpoint");
    assert_eq!(autocheckpoint, 0);
    drop(reader);
    drop(writer);
    assert_eq!(counters.open.load(std::sync::atomic::Ordering::SeqCst), 0);
    // PERSIST_WAL: closing the last connection leaves -wal and -shm on disk (nothing to create on a locked device).
    assert!(dir.path().join("cache.sqlite-wal").exists());
    assert!(dir.path().join("cache.sqlite-shm").exists());
}

#[test]
fn resume_inside_a_transaction_turns_the_commit_into_stale_generation() {
    let (_dir, cache) = temp_cache(4);
    cache
        .write(4, WriteClass::Essential, baseline("s", 10))
        .expect("baseline");
    // Calls: 1 = the batch, 2 = first append, 3 = second append (first one already applied in this transaction).
    let (parked, release) = park_writer_at(&cache, 3);
    let cache = Arc::new(cache);
    let writer = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || {
            cache.write(
                4,
                WriteClass::Essential,
                CacheWrite::Batch(vec![append("s", 10, 2), append("s", 12, 1)]),
            )
        })
    };
    parked
        .recv_timeout(PARK_PROOF)
        .expect("writer parked inside the transaction");
    assert_eq!(cache.active_transaction_count(), 1);
    // The writer holds no epoch gate while it runs SQL, so resume does not wait for it.
    assert_eq!(cache.resume_writes(5), LifecycleOutcome::Applied);
    release.send(()).expect("release");
    let result = writer.join().expect("writer thread");
    assert!(
        matches!(
            result,
            Err(CacheError::StaleGeneration {
                submitted: 4,
                current: 5
            })
        ),
        "{result:?}"
    );
    assert_eq!(cache.active_transaction_count(), 0);
    let snap = cache
        .load_scope(5, ReadClass::Required, "s")
        .expect("load")
        .value
        .expect("scope");
    assert_eq!(
        (snap.baseline_seq, snap.cursor_seq, snap.deltas.len()),
        (10, 10, 0),
        "nothing of the stale batch committed"
    );
    assert!(cache.verify_consistency(5).expect("verify").is_empty());
}

#[test]
fn deadline_inside_a_transaction_rolls_the_whole_batch_back_and_closes() {
    let (dir, cache) = temp_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 0))
        .expect("baseline");
    let (parked, release) = park_writer_at(&cache, 3);
    let cache = Arc::new(cache);
    let writer = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || {
            cache.write(
                1,
                WriteClass::Essential,
                CacheWrite::Batch(vec![
                    append("s", 0, 3),
                    baseline("s", 100),
                    append("s", 100, 1),
                ]),
            )
        })
    };
    parked
        .recv_timeout(PARK_PROOF)
        .expect("writer parked inside the transaction");
    assert_eq!(cache.pause_writes(1), LifecycleOutcome::Applied);
    let quiesce = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || cache.quiesce_and_close(1, 0))
    };
    // Draining is published in the same critical section that sets the writer's cancel flag (deadline 0).
    wait_until("drain started", || cache.phase() == Phase::Draining);
    release.send(()).expect("release");
    let report = quiesce.join().expect("quiesce thread");
    let result = writer.join().expect("writer thread");
    assert!(matches!(result, Err(CacheError::Interrupted)), "{result:?}");
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    assert!(report.deadline_expired);
    assert_eq!(report.cancelled_writes, 1);
    assert_eq!(
        (
            report.open_connections_after,
            report.active_transactions_after
        ),
        (0, 0)
    );
    assert_eq!(
        report.checkpoint, None,
        "no checkpoint once the deadline expired"
    );
    drop(cache);
    let raw = rusqlite::Connection::open(dir.path().join("cache.sqlite")).expect("raw open");
    let (base, cursor): (i64, i64) = raw
        .query_row(
            "SELECT baseline_seq, cursor_seq FROM scopes WHERE scope = 's'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("row");
    let deltas: i64 = raw
        .query_row("SELECT COUNT(*) FROM deltas", [], |r| r.get(0))
        .expect("count");
    assert_eq!(
        (base, cursor, deltas),
        (0, 0, 0),
        "the interrupted batch left no trace"
    );
}

#[test]
fn uncontended_writer_transactions_stay_within_20ms_at_p99() {
    let (_dir, cache) = temp_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("p", 0))
        .expect("baseline");
    for i in 0..300u64 {
        cache
            .write(1, WriteClass::Optional, append("p", i, 1))
            .expect("append");
    }
    let stats = cache.stats();
    assert_eq!(stats.committed_writes, 301);
    assert!(
        stats.tx_p99_micros <= 20_000,
        "p99 {} us",
        stats.tx_p99_micros
    );
}

#[test]
fn refused_and_rolled_back_writes_record_no_commit() {
    let (_dir, cache) = temp_cache(1);
    cache
        .write(1, WriteClass::Essential, baseline("s", 5))
        .expect("baseline");
    let mismatch = cache.write(1, WriteClass::Essential, append("s", 4, 1));
    assert!(
        matches!(
            mismatch,
            Err(CacheError::CursorMismatch {
                expected: 4,
                actual: 5,
                ..
            })
        ),
        "{mismatch:?}"
    );
    let gap = cache.write(
        1,
        WriteClass::Essential,
        CacheWrite::AppendDeltas {
            scope: "s".into(),
            expected_cursor: 5,
            deltas: vec![Delta {
                seq: 7,
                payload: vec![],
            }],
        },
    );
    assert!(
        matches!(
            gap,
            Err(CacheError::SeqGap {
                expected_prev: 5,
                got: 7,
                ..
            })
        ),
        "{gap:?}"
    );
    let unknown = cache.write(1, WriteClass::Essential, append("missing", 0, 1));
    assert!(
        matches!(unknown, Err(CacheError::UnknownScope { .. })),
        "{unknown:?}"
    );
    assert_eq!(cache.stats().committed_writes, 1);
    assert_eq!(cache.active_transaction_count(), 0);
}

#[test]
fn background_again_after_a_deferred_resume_ends_quiescent() {
    let (_dir, cache) = temp_cache(5);
    cache
        .write(5, WriteClass::Essential, baseline("s", 0))
        .expect("baseline");
    // Calls: 1 = the append itself (first between-ops call), parked inside its transaction.
    let (parked, release) = park_writer_at(&cache, 1);
    let cache = Arc::new(cache);
    let writer = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || cache.write(5, WriteClass::Essential, append("s", 0, 1)))
    };
    parked
        .recv_timeout(PARK_PROOF)
        .expect("writer parked inside the transaction");
    assert_eq!(cache.pause_writes(5), LifecycleOutcome::Applied);
    let first = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || cache.quiesce_and_close(5, 60_000))
    };
    wait_until("drain started", || cache.phase() == Phase::Draining);
    // Foreground during the drain, then background again before the drain finished.
    assert_eq!(cache.resume_writes(6), LifecycleOutcome::Deferred);
    assert!(cache.resume_pending());
    let second = {
        let cache = Arc::clone(&cache);
        std::thread::spawn(move || cache.quiesce_and_close(6, 60_000))
    };
    wait_until("second quiesce joined", || !cache.resume_pending());
    release.send(()).expect("release");
    let write = writer.join().expect("writer thread");
    assert!(
        matches!(
            write,
            Err(CacheError::StaleGeneration {
                submitted: 5,
                current: 6
            })
        ),
        "{write:?}"
    );
    let first = first.join().expect("first quiesce");
    let second = second.join().expect("second quiesce");
    assert_eq!(
        (first.outcome, first.phase, first.resumed_during_drain),
        (QuiesceOutcome::Closed, Phase::Quiescent, false),
        "{first:?}"
    );
    assert_eq!(
        (second.outcome, second.phase),
        (QuiesceOutcome::Joined, Phase::Quiescent),
        "{second:?}"
    );
    assert_eq!(cache.phase(), Phase::Quiescent);
    assert_eq!(
        (
            cache.open_connection_count(),
            cache.active_transaction_count()
        ),
        (0, 0)
    );
    assert!(matches!(
        cache.load_scope(6, ReadClass::Required, "s"),
        Err(CacheError::Suspended)
    ));
    assert_eq!(
        cache.open_connection_count(),
        0,
        "nothing reopened in the background"
    );
}

/// A checkpoint the writer starts after replying to a write is not admitted work, so no drain waits for it. A
/// zero-budget quiesce (the background task's expiration) must still close at once: the close cancels and interrupts
/// it instead of waiting behind it. Before, close waited for the checkpoint, however long it ran.
#[test]
fn a_zero_budget_quiesce_never_waits_for_a_post_commit_checkpoint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = CacheConfig {
        journal_size_limit_bytes: 1,
        ..CacheConfig::default()
    };
    let cache = ClientCache::open(dir.path().join("cache.sqlite"), 1, config).expect("open");
    let (parked_tx, parked_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel();
    cache.set_maintenance_hook(Some(Box::new(move |cancelled| {
        let _ = parked_tx.send(());
        // Stands for a long checkpoint: runs until the writer is cancelled (bounded at PARK_PROOF).
        let until = std::time::Instant::now() + PARK_PROOF;
        while !cancelled() && std::time::Instant::now() < until {
            std::thread::yield_now();
        }
        let _ = seen_tx.send(cancelled());
    })));
    cache
        .write(1, WriteClass::Essential, baseline("s", 1))
        .expect("write");
    parked_rx
        .recv_timeout(PARK_PROOF)
        .expect("the writer reached its post-commit checkpoint");
    let started = std::time::Instant::now();
    let report = cache.quiesce_and_close(1, 0);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(2), "the drain waited {took:?}");
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    assert_eq!(report.open_connections_after, 0);
    assert_eq!(report.checkpoint, None);
    assert!(
        seen_rx.recv_timeout(PARK_PROOF).expect("hook finished"),
        "the checkpoint was cancelled"
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let shared = dir.path().join(crate::connection::SHARED_IN_TESTS);
    std::fs::create_dir(&shared).expect("folder");
    let path = shared.join("cache.sqlite");
    let wal = shared.join("cache.sqlite-wal");
    // An older version left the file in WAL and kept its log on disk.
    let old = rusqlite::Connection::open(&path).expect("open");
    crate::connection::set_persist_wal(&old).expect("persist");
    old.execute_batch(
        "PRAGMA journal_mode = WAL; CREATE TABLE old (x INTEGER); INSERT INTO old VALUES (7);",
    )
    .expect("old file");
    drop(old);
    assert!(wal.exists());
    let counters = Arc::new(Counters::default());
    let config = CacheConfig::default();
    for role in [Role::Writer, Role::Reader] {
        let conn = CountedConnection::open(&path, role, &config, &counters).expect("open");
        let pragma = |name: &str| -> String {
            conn.conn()
                .query_row(&format!("PRAGMA {name}"), [], |row| {
                    row.get::<_, rusqlite::types::Value>(0)
                })
                .map(|value| format!("{value:?}"))
                .expect("pragma")
        };
        assert_eq!(pragma("journal_mode"), "Text(\"delete\")");
        if role == Role::Writer {
            assert_eq!(pragma("synchronous"), "Integer(2)");
        }
        let kept: i64 = (conn.conn())
            .query_row("SELECT x FROM old", [], |row| row.get(0))
            .expect("the old row");
        assert_eq!(kept, 7);
        assert!(!wal.exists());
    }
}
