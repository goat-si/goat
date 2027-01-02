//! `thread_marks` and `group_rollups` in the card index file.
//!
//! Older builds ignore both tables, so the index keeps its schema version. A mark row names its thread's log epoch: a
//! thread created again under the same id does not take it up. `group_rollups` is checked against the loaded cards at
//! every open.

use std::collections::HashMap;

use goat2_contracts::{Epoch, GroupRollupCounts};
use rusqlite::{OptionalExtension, Transaction, params};

use super::Index;
use crate::error::Result;
use crate::rollups::{Key, ReadState, RollupWrites};

pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS thread_marks (
      id TEXT PRIMARY KEY, epoch TEXT NOT NULL,
      read_seq INTEGER NOT NULL, news_seq INTEGER NOT NULL, through_seq INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS group_rollups (
      group_key TEXT PRIMARY KEY,
      total INTEGER NOT NULL, running INTEGER NOT NULL, needs_you INTEGER NOT NULL,
      failed_unread INTEGER NOT NULL, unread INTEGER NOT NULL,
      latest_activity_at TEXT, latest_seq INTEGER NOT NULL
    ) WITHOUT ROWID;";

/// Which lines are news in a bot thread ([crate::rollups::is_news_for]). Raise it when that changes.
const BOT_NEWS_RULE: &str = "2";

pub(super) fn write(tx: &Transaction<'_>, writes: &RollupWrites) -> Result<()> {
    if writes.is_empty() {
        return Ok(());
    }
    let mut mark = tx.prepare_cached(
        "INSERT INTO thread_marks (id, epoch, read_seq, news_seq, through_seq)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET epoch = excluded.epoch, read_seq = excluded.read_seq,
           news_seq = excluded.news_seq, through_seq = excluded.through_seq
         WHERE thread_marks.epoch IS NOT excluded.epoch
            OR thread_marks.read_seq IS NOT excluded.read_seq
            OR thread_marks.news_seq IS NOT excluded.news_seq
            OR thread_marks.through_seq IS NOT excluded.through_seq",
    )?;
    for (id, (epoch, state)) in &writes.marks {
        mark.execute(params![
            &**id,
            epoch.as_str(),
            state.read as i64,
            state.news as i64,
            state.through as i64
        ])?;
    }
    let mut put = tx.prepare_cached(
        "INSERT INTO group_rollups (group_key, total, running, needs_you, failed_unread, unread,
           latest_activity_at, latest_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(group_key) DO UPDATE SET total = excluded.total, running = excluded.running,
           needs_you = excluded.needs_you, failed_unread = excluded.failed_unread,
           unread = excluded.unread, latest_activity_at = excluded.latest_activity_at,
           latest_seq = excluded.latest_seq
         WHERE group_rollups.total IS NOT excluded.total
            OR group_rollups.running IS NOT excluded.running
            OR group_rollups.needs_you IS NOT excluded.needs_you
            OR group_rollups.failed_unread IS NOT excluded.failed_unread
            OR group_rollups.unread IS NOT excluded.unread
            OR group_rollups.latest_activity_at IS NOT excluded.latest_activity_at
            OR group_rollups.latest_seq IS NOT excluded.latest_seq",
    )?;
    let mut drop = tx.prepare_cached("DELETE FROM group_rollups WHERE group_key = ?1")?;
    for (key, row) in &writes.groups {
        match row {
            Some(row) => put.execute(params![
                &**key,
                row.total,
                row.running,
                row.needs_you,
                row.failed_unread,
                row.unread,
                row.latest_activity_at,
                row.latest_seq as i64
            ])?,
            None => drop.execute(params![&**key])?,
        };
    }
    Ok(())
}

/// A stored mark: the thread, its log epoch and its read state.
type MarkRow = (Key, Epoch, ReadState);

impl Index {
    /// Bot marks another [BOT_NEWS_RULE] wrote are dropped once, so their threads are scanned again. What was read
    /// stays read.
    pub fn retire_bot_marks(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let rule: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key = 'bot_news_rule'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if rule.as_deref() == Some(BOT_NEWS_RULE) {
            return Ok(());
        }
        tx.execute(
            "UPDATE thread_marks SET news_seq = 0, through_seq = 0
             WHERE id IN (SELECT id FROM cards WHERE kind = 'bot')",
            [],
        )?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('bot_news_rule', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [BOT_NEWS_RULE],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Rows for the next transaction of card rows. A later row replaces the one that waits for the same key.
    pub fn stage(&mut self, writes: RollupWrites) {
        self.staged.marks.extend(writes.marks);
        self.staged.groups.extend(writes.groups);
    }

    /// Write the staged rows alone, in one transaction. `durable`: synced before it returns.
    pub fn write_staged(&mut self, durable: bool) -> Result<()> {
        if self.staged.is_empty() {
            return Ok(());
        }
        if durable {
            self.set_sync(true)?;
        }
        let result = self.write_rows(&[], false);
        if durable {
            self.set_sync(false)?;
        }
        result
    }

    /// Every stored mark. Unreadable ones are dropped: their threads are scanned again.
    pub fn load_marks(&self) -> Vec<MarkRow> {
        let read = || -> rusqlite::Result<Vec<MarkRow>> {
            let mut stmt = self
                .conn
                .prepare("SELECT id, epoch, read_seq, news_seq, through_seq FROM thread_marks")?;
            let rows = stmt.query_map([], |r| {
                let seq = |i| r.get::<_, i64>(i).map(|v| u64::try_from(v).unwrap_or(0));
                Ok((
                    Key::from(r.get::<_, String>(0)?),
                    Epoch::new(r.get::<_, String>(1)?),
                    ReadState {
                        read: seq(2)?,
                        news: seq(3)?,
                        through: seq(4)?,
                    },
                ))
            })?;
            Ok(rows.filter_map(rusqlite::Result::ok).collect())
        };
        read().unwrap_or_default()
    }

    /// Every stored group row's counts. An unreadable table counts as empty and is written again.
    pub fn load_groups(&self) -> HashMap<Key, GroupRollupCounts> {
        let read = || -> rusqlite::Result<HashMap<Key, GroupRollupCounts>> {
            let mut stmt = self.conn.prepare(
                "SELECT group_key, total, running, needs_you, failed_unread, unread FROM group_rollups",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    Key::from(r.get::<_, String>(0)?),
                    GroupRollupCounts {
                        total: r.get(1)?,
                        running: r.get(2)?,
                        needs_you: r.get(3)?,
                        failed_unread: r.get(4)?,
                        unread: r.get(5)?,
                    },
                ))
            })?;
            Ok(rows.filter_map(rusqlite::Result::ok).collect())
        };
        read().unwrap_or_default()
    }
}
