//! P1-03.3 (GOAT 1 #3533): an outside reader (`sqlite3`, a backup script, a snapshot copy) that
//! holds a read transaction on `cards.sqlite` pins its WAL. GOAT 1's writer worker refused every
//! server write once the WAL passed 32,768 frames or its `journal_size_limit`
//! (`packages/shared/src/sqliteWriterWorkerSource.ts:127`, `:163-165` at origin/dev). The store
//! keeps writing past both (the WAL grows), and its checkpoints catch up once the reader has left.

mod common;

use common::*;
use goat2_thread_store::{CardFilter, IndexOutcome, Store, StoreOptions};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

const THREADS: usize = 20;
/// About two WAL frames per finished run (the card row has no secondary indexes to update): enough
/// runs to pass GOAT 1's frame limit.
const RUNS: usize = 20_000;
/// GOAT 1's `backpressureFrames`.
const V1_PAUSE_FRAMES: i64 = 32_768;
/// The store's `journal_size_limit` (`src/index.rs` `JOURNAL_SIZE_LIMIT_BYTES`).
const JOURNAL_SIZE_LIMIT: u64 = 64 * 1024 * 1024;

fn open_store(dir: &Path) -> (Store, goat2_thread_store::StartupReport) {
    Store::open(
        dir,
        StoreOptions {
            fsync: false,
            ..Default::default()
        },
    )
    .unwrap()
}

/// `(frames in the WAL, frames checkpointed)` after a passive checkpoint from another connection.
fn wal_frames(db: &Path) -> (i64, i64) {
    let conn = Connection::open(db).unwrap();
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
        Ok((r.get(1)?, r.get(2)?))
    })
    .unwrap()
}

fn wal_bytes(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("cards.sqlite-wal")).map_or(0, |m| m.len())
}

fn thread(n: usize) -> goat2_thread_store::contract::ThreadId {
    tid(&format!("t{}", n % THREADS))
}

#[test]
fn an_outside_reader_pinning_the_index_wal_never_pauses_store_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cards.sqlite");
    let (store, _) = open_store(dir.path());
    for n in 0..THREADS {
        store
            .create_thread(Some(thread(n)), created(&format!("t{n}"), "/w"))
            .unwrap();
    }
    store.flush().unwrap();

    let reader = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let runs_seen = |c: &Connection| -> String {
        c.query_row("SELECT group_concat(doc) FROM cards", [], |r| r.get(0))
            .unwrap()
    };
    let pinned = runs_seen(&reader);

    // Every finished run writes its thread's index row (a card write-through), and the store's
    // own WAL maintenance runs every 128 index writes, all while the reader holds its snapshot.
    for n in 0..RUNS {
        store
            .append(
                &thread(n),
                full_run(&format!("r{n}"), &format!("i{n}"), "answer"),
            )
            .unwrap();
    }
    store.flush().unwrap();
    for n in 0..THREADS {
        assert_eq!(
            store.cache_error(&thread(n)),
            None,
            "t{n} reached the index"
        );
    }
    assert_eq!(
        runs_seen(&reader),
        pinned,
        "the reader still sees its snapshot"
    );
    let (log, done) = wal_frames(&db);
    assert!(
        log > V1_PAUSE_FRAMES,
        "the WAL passed GOAT 1's frame limit: {log}"
    );
    assert!(
        wal_bytes(dir.path()) > JOURNAL_SIZE_LIMIT,
        "the WAL passed its size limit: {} bytes",
        wal_bytes(dir.path())
    );
    assert!(
        done < log,
        "the reader holds the checkpoint back: {done} of {log} frames"
    );

    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    let (log, done) = wal_frames(&db);
    assert_eq!(
        done, log,
        "the WAL checkpoints fully once the reader is gone"
    );
    // The next writes restart the WAL from its beginning and cut the file back to the limit.
    for n in RUNS..RUNS + 300 {
        store
            .append(
                &thread(n),
                full_run(&format!("r{n}"), &format!("i{n}"), "answer"),
            )
            .unwrap();
    }
    store.flush().unwrap();
    assert!(
        wal_bytes(dir.path()) <= JOURNAL_SIZE_LIMIT,
        "the WAL is back under its limit: {} bytes",
        wal_bytes(dir.path())
    );
    store.close().unwrap();

    let (store, report) = open_store(dir.path());
    assert!(
        matches!(report.index, IndexOutcome::Loaded),
        "{:?}",
        report.index
    );
    let cards = store.find(&CardFilter::default());
    assert_eq!(cards.len(), THREADS);
    let runs: u64 = cards
        .iter()
        .map(|card| store.fold(&card.id).unwrap().unwrap().counters.runs)
        .sum();
    assert_eq!(
        runs,
        (RUNS + 300) as u64,
        "every run is in the reopened store"
    );
}
