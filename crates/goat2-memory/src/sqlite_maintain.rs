//! Shared best-effort SQLite maintenance for `goat2-memory` stores (Layer 0).

use std::time::Duration;

use rusqlite::Connection;

const DEFAULT_SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;

/// Best-effort bounded incremental vacuum + non-blocking WAL checkpoint (`PASSIVE`, then
/// zero-timeout `TRUNCATE` when idle or `truncate == true`).
///
/// Guards `vacuum_pages > 0` because SQLite interprets `PRAGMA incremental_vacuum(0)` as an
/// unbounded vacuum of ALL freelist pages.
pub(crate) fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    if vacuum_pages > 0
        && let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    checkpoint_wal(conn, truncate);
}

/// Best-effort non-blocking WAL checkpoint (`PASSIVE`, plus zero-timeout `TRUNCATE` when idle
/// or `truncate == true`), restoring the connection's prior `busy_timeout`.
pub(crate) fn checkpoint_wal(conn: &Connection, truncate: bool) {
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let prev_timeout_ms = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
            .ok()
            .and_then(|ms| u64::try_from(ms).ok())
            .unwrap_or(DEFAULT_SQLITE_BUSY_TIMEOUT_MS);
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(prev_timeout_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintain_sqlite_zero_vacuum_pages_skips_freelist_reclaim() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("mem_zero.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.busy_timeout(Duration::from_millis(5_000)).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             CREATE TABLE t (id INTEGER PRIMARY KEY, payload BLOB);
             INSERT INTO t (payload)
             SELECT zeroblob(4096) FROM (
                 WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 80)
                 SELECT x FROM cnt
             );
             DELETE FROM t WHERE id <= 60;",
        )
        .unwrap();

        let before: i64 = conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(before > 20);

        maintain_sqlite(&conn, 0, true);

        let after: i64 = conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert_eq!(after, before);
        let timeout: i64 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 5_000);
    }
}
