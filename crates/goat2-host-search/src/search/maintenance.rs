//! Background SQLite hygiene, auto_vacuum migration, pair-index migration, and scrub helpers.

use std::sync::atomic::Ordering;

use rusqlite::{Connection, OptionalExtension, params};

use super::schema::{index_pairs, unindex_pairs};
use super::sqlite::{
    AUTO_VACUUM_MIGRATION_MAX_BYTES, META_AUTO_VACUUM_MIGRATION_ATTEMPTED,
    SEARCH_MAINTENANCE_WRITE_INTERVAL, SQLITE_INCREMENTAL_VACUUM_PAGES, maintain_sqlite,
};
use super::{SearchIndex, SearchResult, documents, lock};

fn migrate_auto_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    let mode: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if mode == 2
        || conn
            .prepare("SELECT 1 FROM meta WHERE key = ?1")?
            .exists([META_AUTO_VACUUM_MIGRATION_ATTEMPTED])?
    {
        return Ok(());
    }
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    let too_large = db_bytes > AUTO_VACUUM_MIGRATION_MAX_BYTES;
    if too_large {
        tracing::info!(
            db_bytes,
            max_bytes = AUTO_VACUUM_MIGRATION_MAX_BYTES,
            "skipping search index auto_vacuum VACUUM migration above size cap"
        );
    }
    let result = if too_large {
        Ok(())
    } else {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .and_then(|()| conn.execute_batch("VACUUM;"))
    };
    // A caller's time limit must not consume the one background attempt.
    if !matches!(&result, Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted))
    {
        conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [
                META_AUTO_VACUUM_MIGRATION_ATTEMPTED,
                if too_large { "skipped_size" } else { "1" },
            ],
        )?;
    }
    result
}

impl SearchIndex {
    /// True if a pre-existing DB needs a one-time background migration to `auto_vacuum = INCREMENTAL`.
    pub fn needs_auto_vacuum_migration(&self) -> bool {
        self.needs_auto_vacuum_migration.load(Ordering::SeqCst)
    }

    /// One-time background migration for pre-existing `search.sqlite` databases created with
    /// `auto_vacuum = NONE`. Records an attempt marker in `meta` so errors never retry endlessly,
    /// and skips databases larger than 256 MiB.
    pub fn migrate_auto_vacuum_if_needed(&self) {
        let conn = lock(&self.write);
        if let Err(why) = self.migrate_auto_vacuum_locked(&conn) {
            tracing::warn!(%why, "search index auto_vacuum migration failed");
        }
    }

    pub(super) fn migrate_auto_vacuum_locked(&self, conn: &Connection) -> rusqlite::Result<()> {
        let result = migrate_auto_vacuum(conn);
        if !matches!(&result, Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted))
        {
            self.needs_auto_vacuum_migration
                .store(false, Ordering::SeqCst);
        }
        result
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or blocks concurrent readers.
    pub fn maintain(&self, truncate: bool) {
        let conn = lock(&self.write);
        self.schedule_merges();
        self.merge_step(&conn);
        maintain_sqlite(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
        self.writes_since_maintenance.store(0, Ordering::Relaxed);
    }

    pub(super) fn maybe_maintain_locked(&self, conn: &Connection) {
        self.note_index_write();
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed);
        if prev + 1 >= SEARCH_MAINTENANCE_WRITE_INTERVAL {
            self.writes_since_maintenance.store(0, Ordering::Relaxed);
            // The indexer runs the FTS work only once its queue goes quiet.
            self.schedule_merges();
            maintain_sqlite(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
        }
    }

    /// One bounded transaction, resumable even when messages are concurrently written.
    pub(super) fn migrate_pairs_batch(&self, batch: usize) -> SearchResult<bool> {
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        let cursor: Option<i64> = tx
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'pairs_cursor'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let (count, last, bytes) = {
            let mut stmt = tx.prepare("SELECT rowid, text, indexed FROM messages WHERE rowid >= ?1 ORDER BY rowid LIMIT ?2")?;
            let start = cursor.map(|n| n.saturating_add(1)).unwrap_or(i64::MIN);
            let mut rows = stmt.query(params![start, batch as i64])?;
            let mut count = 0;
            let mut last = None;
            let mut bytes = 0usize;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let text: String = row.get(1)?;
                let indexed: bool = row.get(2)?;
                let normalized: String =
                    unicode_normalization::UnicodeNormalization::nfc(text.as_str()).collect();
                if normalized != text {
                    tx.execute(
                        "UPDATE messages SET text = ?2 WHERE rowid = ?1",
                        params![rowid, normalized],
                    )?;
                    if indexed {
                        tx.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])?;
                        tx.execute(
                            "INSERT INTO message_search(rowid, text) VALUES (?1, ?2)",
                            params![rowid, normalized],
                        )?;
                    }
                }
                if indexed {
                    // A live append can have indexed this row before the migration reached it.
                    unindex_pairs(&tx, rowid)?;
                    let bigrams = index_pairs(&tx, rowid, &normalized)?;
                    tx.execute(
                        "UPDATE messages SET cjk_bigrams = ?2 WHERE rowid = ?1",
                        params![rowid, bigrams],
                    )?;
                }
                count += 1;
                last = Some(rowid);
                bytes = bytes.saturating_add(text.len());
                if bytes >= 1024 * 1024 {
                    break;
                }
            }
            (count, last, bytes)
        };
        let done = last == Some(i64::MAX) || (count < batch && bytes < 1024 * 1024);
        if done {
            tx.execute("INSERT INTO meta(key,value) VALUES('pairs_complete','1') ON CONFLICT(key) DO UPDATE SET value='1'", [])?;
            tx.execute("DELETE FROM meta WHERE key='pairs_cursor'", [])?;
        } else if let Some(rowid) = last {
            tx.execute("INSERT INTO meta(key,value) VALUES('pairs_cursor',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [rowid.to_string()])?;
        }
        tx.commit()?;
        if done {
            self.pairs_complete.store(true, Ordering::SeqCst);
        }
        Ok(done)
    }

    /// Clears the second copy of the pair terms of up to `batch` rows after `cursor`, in one
    /// transaction. `pair_search` keeps its terms: no trigger fires on this change. Returns the
    /// last row changed, None when none is left.
    pub(super) fn clear_pair_text_batch(
        &self,
        cursor: i64,
        batch: usize,
    ) -> SearchResult<Option<i64>> {
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        let rowids: Vec<i64> = tx
            .prepare_cached(
                "SELECT rowid FROM messages
                 WHERE rowid > ?1 AND cjk_bigrams IS NOT NULL AND cjk_bigrams <> ''
                 ORDER BY rowid LIMIT ?2",
            )?
            .query_map(params![cursor, batch as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if !rowids.is_empty() {
            let mut update =
                tx.prepare_cached("UPDATE messages SET cjk_bigrams = '' WHERE rowid = ?1")?;
            for rowid in &rowids {
                update.execute([rowid])?;
            }
        }
        tx.commit()?;
        Ok(rowids.last().copied())
    }

    /// Clear what deleted rows left in the file: a contentless FTS table keeps their terms until
    /// its segments merge, and SQLite keeps their pages. False when a reader kept the database busy.
    pub(crate) fn scrub(&self) -> SearchResult<bool> {
        let conn = lock(&self.write);
        conn.execute_batch(
            "INSERT INTO message_search(message_search) VALUES ('optimize');
             INSERT INTO pair_search(pair_search) VALUES ('optimize');",
        )?;
        conn.execute_batch(documents::queue::OPTIMIZE)?;
        conn.execute_batch("VACUUM;")?;
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        Ok(busy == 0)
    }
}
