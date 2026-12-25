//! Repairs a damaged text index. Opening the index file reads none of the FTS pages, so without this a damaged one failed
//! every search and append until a person deleted the file.

use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_thread_store::sqlite_space::{FtsCheck, FtsHealth, heal_fts, is_damage};
use rusqlite::{Connection, Transaction, params};

use super::{
    DROP_PAIR_TRIGGER_SQL, PAIR_TRIGGER_SCHEMA, SearchError, SearchIndex, SearchResult, documents,
    index_pairs, lock,
};

/// Set when the damage is beyond a repair in place: the next open makes the file again and the backfill fills it.
pub(super) const META_DAMAGED: &str = "text_index_damaged";

/// How long the check may hold the writer. A larger index is not checked to the end; damage in it shows as an error of
/// the backfill, or in the check of a later start whose pages are in memory.
pub(super) const START_CHECK: FtsCheck = FtsCheck::Within(Duration::from_secs(2));

impl SearchIndex {
    /// Repairs the index when a write of the backfill met damage. Without that the backfill would try the same write
    /// forever. Damage that is still there after one repair is somewhere else in the file, which the next open makes
    /// again.
    pub(super) fn heal_after(&self, why: &SearchError) {
        let SearchError::Sql(sql) = why else { return };
        if !is_damage(sql) {
            return;
        }
        let healed = if self.damage_met.swap(true, Ordering::SeqCst) {
            recreate_at_next_open(&lock(&self.write)).map_err(SearchError::from)
        } else {
            self.heal(FtsCheck::KnownDamaged).map(drop)
        };
        if let Err(why) = healed {
            tracing::warn!(%why, "search index: damaged text index not repaired");
        }
    }

    /// Checks the text indexes of messages and documents as far as `check` asks and fills damaged ones again from
    /// `messages` and `document_text`. No thread and no document is read. Runs on the backfill thread and ends at once
    /// with [SearchIndex::stop_backfill]. The answer is the messages' unless only the documents were not healthy.
    pub(super) fn heal(&self, check: FtsCheck) -> SearchResult<FtsHealth> {
        let messages = self.heal_tables(&["message_search", "pair_search"], check, refill)?;
        let documents = self.heal_tables(
            &documents::queue::TEXT_INDEXES,
            check,
            documents::queue::refill,
        )?;
        Ok(if messages == FtsHealth::Healthy {
            documents
        } else {
            messages
        })
    }

    fn heal_tables(
        &self,
        tables: &[&str],
        check: FtsCheck,
        refill: fn(&Transaction<'_>) -> rusqlite::Result<()>,
    ) -> SearchResult<FtsHealth> {
        let mut conn = lock(&self.write);
        let health = heal_fts(&mut conn, tables, check, &self.stop, refill)?;
        match health {
            FtsHealth::Healthy => {}
            FtsHealth::Stopped => {
                tracing::info!("search index: text index check or repair not finished");
            }
            FtsHealth::Repaired => tracing::warn!("search index: damaged text index repaired"),
            FtsHealth::Beyond => recreate_at_next_open(&conn)?,
        }
        Ok(health)
    }
}

fn recreate_at_next_open(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
        [META_DAMAGED],
    )?;
    tracing::warn!("search index: the index file is damaged; the next start makes it again");
    Ok(())
}

fn refill(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    // The triggers would take terms out of the table that was just emptied.
    tx.execute_batch(DROP_PAIR_TRIGGER_SQL)?;
    let mut rows =
        tx.prepare("SELECT rowid, text FROM messages WHERE indexed = 1 ORDER BY rowid")?;
    let mut rows = rows.query([])?;
    let mut insert = tx.prepare("INSERT INTO message_search (rowid, text) VALUES (?1, ?2)")?;
    let mut mark = tx.prepare("UPDATE messages SET cjk_bigrams = ?2 WHERE rowid = ?1")?;
    while let Some(row) = rows.next()? {
        let rowid: i64 = row.get(0)?;
        let text: String = row.get(1)?;
        insert.execute(params![rowid, text])?;
        mark.execute(params![rowid, index_pairs(tx, rowid, &text)?])?;
    }
    tx.execute_batch(PAIR_TRIGGER_SCHEMA)
}
