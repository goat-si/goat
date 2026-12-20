use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode};

use super::*;
use crate::error::StoreError;
use crate::index::{INDEX_FILE, Index};
use crate::store::{Store, StoreOptions};

fn wal_path(db: &Path) -> PathBuf {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

#[test]
fn default_migration_preflight_threshold_is_32_gib() {
    assert_eq!(
        DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES,
        32 * 1024 * 1024 * 1024
    );
}

#[test]
fn migration_preflight_checks_combined_db_and_wal_threshold_and_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("giant.sqlite");

    // Brand-new missing DB passes any positive threshold.
    let missing = check_migration_preflight(&db, 1024).unwrap();
    assert_eq!(missing.db_bytes, 0);
    assert_eq!(missing.wal_bytes, 0);
    assert_eq!(missing.total_bytes, 0);

    // Combined DB + WAL below threshold passes; equal or above fails closed.
    std::fs::write(&db, vec![b'd'; 600]).unwrap();
    std::fs::write(wal_path(&db), vec![b'w'; 500]).unwrap();

    let ok = check_migration_preflight(&db, 1101).unwrap();
    assert_eq!(ok.db_bytes, 600);
    assert_eq!(ok.wal_bytes, 500);
    assert_eq!(ok.total_bytes, 1100);
    assert_eq!(ok.threshold_bytes, 1101);

    // Exact boundary (`total == threshold`) fails closed even though DB alone < threshold.
    let err = check_migration_preflight(&db, 1100).unwrap_err();
    match &err {
        MigrationPreflightError::ExceedsThreshold {
            db_bytes,
            wal_bytes,
            total_bytes,
            threshold_bytes,
            ..
        } => {
            assert_eq!(*db_bytes, 600);
            assert_eq!(*wal_bytes, 500);
            assert_eq!(*total_bytes, 1100);
            assert_eq!(*threshold_bytes, 1100);
        }
        other => panic!("expected ExceedsThreshold, got {other:?}"),
    }
    let msg = err.to_string();
    assert!(msg.contains("1100 bytes"), "{msg}");
    assert!(msg.contains("600 DB + 500 WAL"), "{msg}");
    assert!(msg.contains("back up"), "{msg}");
}

#[test]
fn exit_wal_for_rollback_folds_wal_switches_to_delete_and_releases_exclusive_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("rollback.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.busy_timeout(Duration::ZERO).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    conn.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
         INSERT INTO items (id, body) VALUES (1, 'alpha'), (2, 'beta');",
    )
    .unwrap();
    assert!(
        std::fs::metadata(wal_path(&db)).map_or(0, |m| m.len()) > 0,
        "fixture must have live WAL frames before exit"
    );

    let after_mode = exit_wal_for_rollback(&conn).unwrap();
    assert_eq!(after_mode, "delete");

    let reported_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(reported_mode.to_ascii_lowercase(), "delete");
    let locking_mode: String = conn
        .query_row("PRAGMA locking_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(locking_mode.to_ascii_lowercase(), "normal");
    assert_eq!(
        std::fs::metadata(wal_path(&db)).map_or(0, |m| m.len()),
        0,
        "-wal sidecar must be removed after WAL exit"
    );

    // Prove OS exclusive lock was actually released: another connection with zero busy_timeout
    // can immediately begin an IMMEDIATE write transaction and read all rows.
    let peer = Connection::open(&db).unwrap();
    peer.busy_timeout(Duration::ZERO).unwrap();
    peer.execute_batch(
        "BEGIN IMMEDIATE; INSERT INTO items (id, body) VALUES (3, 'gamma'); COMMIT;",
    )
    .unwrap();
    let count: i64 = peer
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn exit_wal_for_rollback_fails_closed_when_contended_and_restores_normal_locking_mode() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("contended.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.busy_timeout(Duration::ZERO).unwrap();
    conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
        .unwrap();
    conn.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
         INSERT INTO items (id, body) VALUES (1, 'alpha');",
    )
    .unwrap();

    // Another connection holds a read snapshot, preventing EXCLUSIVE lock acquisition.
    let reader = Connection::open(&db).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM items;")
        .unwrap();

    let err = exit_wal_for_rollback(&conn).unwrap_err();
    assert!(
        matches!(
            err.sqlite_error_code(),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
        ),
        "expected busy/locked error, got {err:?}"
    );
    let locking_mode: String = conn
        .query_row("PRAGMA locking_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(locking_mode.to_ascii_lowercase(), "normal");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    // Once the reader ends, a third connection can immediately write (proving `conn` did not
    // remain stuck holding an exclusive lock after the failed WAL exit).
    reader.execute_batch("COMMIT;").unwrap();
    let third = Connection::open(&db).unwrap();
    third.busy_timeout(Duration::ZERO).unwrap();
    third
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO items (id, body) VALUES (2, 'beta'); COMMIT;")
        .unwrap();
    let count: i64 = third
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn exit_wal_for_rollback_rejects_active_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("in_tx.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
        .unwrap();
    conn.execute_batch("CREATE TABLE t (n INTEGER); BEGIN;")
        .unwrap();
    let err = exit_wal_for_rollback(&conn).unwrap_err();
    assert_eq!(err.sqlite_error_code(), Some(ErrorCode::ApiMisuse));
    conn.execute_batch("ROLLBACK;").unwrap();
}

#[test]
fn index_and_store_open_fail_closed_before_destructive_migration_above_preflight_threshold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(INDEX_FILE);
    let (index, _) = Index::open(&path, false).unwrap();
    index.set_meta("complete", "1").unwrap();
    drop(index);

    // Healthy up-to-date index opens normally even if its size exceeds a tiny preflight limit,
    // because no destructive migration or rewrite is needed.
    let (db_bytes, wal_bytes) = sqlite_db_and_wal_bytes(&path).unwrap();
    let total = db_bytes + wal_bytes;
    assert!(total > 0);
    let (opened, reason) = Index::open_with_preflight_limit(&path, false, 1).unwrap();
    assert!(reason.is_none());
    drop(opened);

    // Simulate a schema-version mismatch requiring destructive rebuild + extra WAL bytes.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA user_version = 99; INSERT INTO meta(key, value) VALUES ('k', 'v');")
        .unwrap();
    drop(conn);
    let before_bytes = std::fs::read(&path).unwrap();
    let (db_before, wal_before) = sqlite_db_and_wal_bytes(&path).unwrap();

    // Failing closed leaves the DB and WAL untouched on disk (no checkpoint or unlink).
    let err = match Index::open_with_preflight_limit(&path, false, db_before + wal_before) {
        Ok(_) => panic!("schema mismatch above preflight threshold must fail closed"),
        Err(err) => err,
    };
    assert!(
        matches!(
            err,
            StoreError::MigrationPreflight(MigrationPreflightError::ExceedsThreshold { .. })
        ),
        "unexpected error: {err:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before_bytes);

    // Store::open also enforces opts.migration_preflight_max_bytes before rebuilding.
    let store_err = match Store::open(
        dir.path(),
        StoreOptions {
            fsync: false,
            migration_preflight_max_bytes: db_before + wal_before,
            ..StoreOptions::default()
        },
    ) {
        Ok(_) => panic!("Store::open must fail closed on giant schema mismatch"),
        Err(err) => err,
    };
    assert!(
        matches!(
            store_err,
            StoreError::MigrationPreflight(MigrationPreflightError::ExceedsThreshold { .. })
        ),
        "unexpected store error: {store_err:?}"
    );

    // Raising the threshold above DB + WAL lets the rebuild proceed cleanly.
    let (_rebuilt, reason) =
        Index::open_with_preflight_limit(&path, false, db_before + wal_before + 1024).unwrap();
    assert!(matches!(
        reason,
        Some(crate::index::RebuildReason::SchemaMismatch(99))
    ));
}
