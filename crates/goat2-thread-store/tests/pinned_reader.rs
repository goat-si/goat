//! P1-03.3 (GOAT 1 #3533): an outside reader (`sqlite3`, a backup script, a snapshot copy) that
//! holds a read transaction on `cards.sqlite` pins its WAL. GOAT 1's writer worker paused every
//! server write while the WAL stayed past its limit. The store keeps writing (the WAL grows) and its
//! passive checkpoints catch up once the reader has left.

mod common;

use common::*;
use goat2_thread_store::{CardFilter, IndexOutcome, Store, StoreOptions};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

/// More index writes than the store's maintenance interval (128 operations), so its own WAL
/// checkpoint runs while the reader is still there.
const THREADS: usize = 150;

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

#[test]
fn an_outside_reader_pinning_the_index_wal_never_pauses_store_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cards.sqlite");
    let (store, _) = open_store(dir.path());
    store
        .create_thread(Some(tid("seed")), created("seed", "/w"))
        .unwrap();
    store.flush().unwrap();

    let reader = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let count = |c: &Connection| -> i64 {
        c.query_row("SELECT count(*) FROM cards", [], |r| r.get(0))
            .unwrap()
    };
    let pinned = count(&reader);

    // Every create and append writes the thread's index row (the dirty mark is a durable write
    // before the log changes, so a refused index write fails the call).
    for n in 0..THREADS {
        let id = tid(&format!("t{n}"));
        store
            .create_thread(Some(id.clone()), created(&format!("t{n}"), "/w"))
            .unwrap();
        store.append(&id, full_run("r1", "i1", "answer")).unwrap();
    }
    store.flush().unwrap();
    for n in 0..THREADS {
        let id = tid(&format!("t{n}"));
        assert_eq!(store.cache_error(&id), None, "{id} reached the index");
    }
    assert_eq!(count(&reader), pinned, "the reader still sees its snapshot");
    let (log, done) = wal_frames(&db);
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
    store.close().unwrap();

    let (store, report) = open_store(dir.path());
    assert!(
        matches!(report.index, IndexOutcome::Loaded),
        "{:?}",
        report.index
    );
    assert_eq!(store.find(&CardFilter::default()).len(), THREADS + 1);
}
