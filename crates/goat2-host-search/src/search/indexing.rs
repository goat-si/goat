//! Live append indexing, log-to-index reconciliation, catch-up, rebuild, and rowid allocation.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

use goat2_contracts::{
    Actor, DeliveryOutcome, LogEvent, LogLine, ThreadCard, ThreadId, TurnItemBody,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::backfill::{NoPressure, Step};
use super::documents::queue::enqueue;
use super::documents::source::{DocumentRef, attached, named};
use super::schema::{
    DROP_PAIR_TRIGGER_SQL, PAIR_TRIGGER_SCHEMA, index_pairs, parse_us, read_row, write_row,
};
use super::{
    Progress, SearchError, SearchIndex, SearchResult, SyncReport, documents, lock, rules, store_err,
};
use crate::store::ThreadStore;

/// How many times a write retries after reading a gap it found.
const APPLY_ATTEMPTS: usize = 4;

/// Rowid slots per microsecond: 2^10 (µs × 2^10 stays inside i64 until the year 2255). Message
/// times carry nanoseconds, so rows a fraction of a millisecond apart keep their time order.
pub(super) const ROWID_SLOTS: i64 = 1 << 10;

/// The first rowid of the microsecond a message time falls in.
pub(super) fn rowid_base(at: &str) -> i64 {
    // Clamped so the product stays inside i64 (times before 1970 sort below, as they are).
    let limit = i64::MAX / ROWID_SLOTS - 1;
    parse_us(at)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_micros())
        .clamp(-limit, limit)
        * ROWID_SLOTS
}

/// A message rowid from its time: microseconds × [ROWID_SLOTS] plus a slot, so rowid order is
/// message order across threads and paths (append, catch-up, backfill). Within a microsecond,
/// appends take the slots above every row already there (from the middle up), and the backfill
/// takes blocks below them ([alloc_rowids_below]): it writes newest threads first, so each
/// thread it writes is older than the ones written before it.
pub(super) fn alloc_rowid(conn: &Connection, at: &str) -> SearchResult<i64> {
    let base = rowid_base(at);
    let taken: Option<i64> = conn
        .prepare_cached("SELECT max(rowid) FROM messages WHERE rowid >= ?1 AND rowid < ?1 + ?2")?
        .query_row([base, ROWID_SLOTS], |r| r.get(0))?;
    let mut rowid = taken.map_or(base + ROWID_SLOTS / 2, |t| t + 1);
    // Only a microsecond with 2^9 appended messages would spill into the next one.
    let mut exists = conn.prepare_cached("SELECT 1 FROM messages WHERE rowid = ?1")?;
    while exists.exists([rowid])? {
        rowid += 1;
    }
    Ok(rowid)
}

/// The first of `count` consecutive rowids for one thread's messages in one microsecond, below
/// every row already in it: the backfill writes newest threads first, so a thread
/// it writes later sorts below, and the thread's own messages keep their log order. Falls back
/// to [alloc_rowid] order only if a microsecond's lower half were full (2^9 rows).
pub(super) fn alloc_rowids_below(
    conn: &Connection,
    base: i64,
    count: i64,
) -> SearchResult<Option<i64>> {
    let lowest: Option<i64> = conn
        .prepare_cached("SELECT min(rowid) FROM messages WHERE rowid >= ?1 AND rowid < ?1 + ?2")?
        .query_row([base, ROWID_SLOTS], |r| r.get(0))?;
    let start = lowest.unwrap_or(base + ROWID_SLOTS / 2) - count;
    Ok((start >= base).then_some(start))
}

/// One line's ops, built before the index lock (blob reads included).
pub(super) struct Prepared {
    pub(super) seq: u64,
    pub(super) at: String,
    pub(super) ops: Vec<Op>,
}

pub(super) fn prepare(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    lines: &[LogLine],
    delivered: &Delivered,
) -> SearchResult<Vec<Prepared>> {
    lines
        .iter()
        .map(|line| {
            Ok(Prepared {
                seq: line.seq,
                at: line.at.clone(),
                ops: ops_of(store, thread, line, delivered)?,
            })
        })
        .collect()
}

/// A person's inputs still waiting for the engine before an append, by input id, with their
/// current text (queued edits applied): a delivery in that append indexes from it when the index
/// has no pending row for the input (its `input.accepted` is in lines a not-yet-backfilled thread
/// still lacks).
pub type Delivered = HashMap<String, String>;

/// [Delivered] from a fold read before the append.
pub fn delivered_texts(fold: &goat2_contracts::Fold) -> Delivered {
    fold.queued_inputs
        .iter()
        .chain(&fold.pending_steers)
        .filter(|q| q.source.is_human())
        .map(|q| (q.input_id.to_string(), q.text.clone()))
        .collect()
}

/// What one log line does to the index.
pub(super) enum Op {
    /// A person's input entered the mailbox: kept aside until it reaches the engine.
    Accept {
        id: String,
        text: String,
        attached: Vec<DocumentRef>,
    },
    /// A queued input was edited.
    Edit { id: String, text: String },
    /// A queued input was cancelled (or became a placeholder).
    Cancel { id: String },
    /// An input reached the engine: it becomes searchable (unless its text is a placeholder).
    /// `text` is its text from before the append, for an input with no pending row.
    Deliver { id: String, text: Option<String> },
    /// A finished message, replacing an earlier copy with the same id in the same run (an
    /// assistant message's `run`; empty for a person's message, keyed by its input id).
    Finished {
        id: String,
        run: String,
        role: &'static str,
        text: String,
        attached: Vec<DocumentRef>,
    },
}

pub(super) fn ops_of(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    line: &LogLine,
    delivered: &Delivered,
) -> SearchResult<Vec<Op>> {
    let deliver = |id: &goat2_contracts::InputId| Op::Deliver {
        id: id.to_string(),
        text: delivered.get(id.as_str()).map(|t| rules::indexed_text(t)),
    };
    Ok(match &line.event {
        // Kept even when it is a placeholder: a queued edit can still give it text; the
        // delivery decides.
        LogEvent::InputAccepted(input) if input.from.is_human() => vec![Op::Accept {
            id: input.input_id.to_string(),
            text: rules::indexed_text(&input.text),
            attached: attached(&input.attachments),
        }],
        LogEvent::InputChanged(change) => {
            let id = change.input_id.to_string();
            if change.cancelled == Some(true) {
                vec![Op::Cancel { id }]
            } else if let Some(text) = &change.text {
                vec![Op::Edit {
                    id,
                    text: rules::indexed_text(text),
                }]
            } else {
                vec![]
            }
        }
        LogEvent::RunStarted(run) => run.input_ids.iter().map(deliver).collect(),
        LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
            vec![deliver(&d.input_id)]
        }
        LogEvent::ItemCompleted(done) => {
            let (role, message_id, text, run, attached) = match &done.item.body {
                TurnItemBody::AssistantMessage {
                    message_id,
                    text,
                    streaming: false,
                    ..
                } => (
                    "assistant",
                    message_id,
                    text,
                    done.run_id.to_string(),
                    Vec::new(),
                ),
                TurnItemBody::UserMessage {
                    created_by: Actor::User,
                    message_id,
                    text,
                    attachments,
                    ..
                } => (
                    "user",
                    message_id,
                    text,
                    String::new(),
                    attached(attachments),
                ),
                _ => return Ok(vec![]),
            };
            let full = match &done.blob {
                Some(blob) => {
                    let bytes = store.read_blob(thread, blob).map_err(store_err)?;
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                None => text.clone(),
            };
            if attached.is_empty() && !is_message_text(&full) {
                vec![]
            } else {
                vec![Op::Finished {
                    id: message_id.to_string(),
                    run,
                    role,
                    text: rules::indexed_text(&full),
                    attached,
                }]
            }
        }
        _ => vec![],
    })
}

/// Apply one line's ops to the index rows (live appends and catch-up).
fn apply_ops(tx: &Transaction<'_>, thread: &str, at: &str, ops: &[Op]) -> SearchResult<()> {
    for op in ops {
        match op {
            Op::Accept { id, text, attached } => {
                let exists = tx
                    .prepare_cached(
                        "SELECT 1 FROM messages WHERE thread_id = ?1 AND message_id = ?2
                           AND run_id = ''",
                    )?
                    .exists(params![thread, id])?;
                if exists {
                    continue;
                }
                let rowid = alloc_rowid(tx, at)?;
                tx.prepare_cached(
                    "INSERT INTO messages
                       (rowid, thread_id, message_id, role, created_at, text, indexed)
                     VALUES (?1, ?2, ?3, 'user', ?4, ?5, 0)",
                )?
                .execute(params![rowid, thread, id, at, text])?;
                enqueue(tx, thread, id, "", "user", at, attached, false)?;
            }
            Op::Edit { id, text } => {
                tx.prepare_cached(
                    "UPDATE messages SET text = ?3 WHERE thread_id = ?1 AND message_id = ?2
                       AND run_id = '' AND indexed = 0",
                )?
                .execute(params![thread, id, text])?;
            }
            Op::Cancel { id } => {
                tx.prepare_cached(
                    "DELETE FROM messages WHERE thread_id = ?1 AND message_id = ?2
                       AND run_id = '' AND indexed = 0",
                )?
                .execute(params![thread, id])?;
                documents::queue::cancel(tx, thread, id)?;
            }
            Op::Deliver { id, text } => {
                let row: Option<(i64, String, bool, String)> = tx
                    .prepare_cached(
                        "SELECT rowid, text, indexed, created_at FROM messages WHERE thread_id = ?1
                           AND message_id = ?2 AND run_id = ''",
                    )?
                    .query_row(params![thread, id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })
                    .optional()?;
                documents::queue::deliver(tx, thread, id)?;
                let named = match &row {
                    Some((_, _, true, _)) => Vec::new(),
                    Some((_, pending, false, _)) => named(pending),
                    None => text.as_deref().map(named).unwrap_or_default(),
                };
                // With the time of its message, which is when the input was accepted.
                let sent = row.as_ref().map_or(at, |(_, _, _, sent)| sent);
                enqueue(tx, thread, id, "", "user", sent, &named, true)?;
                match row {
                    Some((_, _, true, _)) => {}
                    Some((rowid, pending, false, _)) => {
                        if is_message_text(&pending) {
                            tx.prepare_cached(
                                "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                            )?
                            .execute(params![rowid, pending])?;
                            let bigrams = index_pairs(tx, rowid, &pending)?;
                            tx.prepare_cached(
                                "UPDATE messages SET indexed = 1, cjk_bigrams = ?2 WHERE rowid = ?1",
                            )?
                            .execute(params![rowid, bigrams])?;
                        } else {
                            tx.prepare_cached("DELETE FROM messages WHERE rowid = ?1")?
                                .execute([rowid])?;
                        }
                    }
                    // Accepted in lines this index lacks (a thread the backfill has not reached):
                    // the text from before the append.
                    None => {
                        if let Some(text) = text.as_deref().filter(|t| is_message_text(t)) {
                            let rowid = alloc_rowid(tx, at)?;
                            let bigrams = index_pairs(tx, rowid, text)?;
                            tx.prepare_cached(
                                "INSERT INTO messages
                                   (rowid, thread_id, message_id, role, created_at, text, indexed, cjk_bigrams)
                                 VALUES (?1, ?2, ?3, 'user', ?4, ?5, 1, ?6)",
                            )?
                            .execute(params![rowid, thread, id, at, text, bigrams])?;
                            tx.prepare_cached(
                                "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                            )?
                            .execute(params![rowid, text])?;
                        }
                    }
                }
            }
            Op::Finished {
                id,
                run,
                role,
                text,
                attached,
            } => {
                delete_message(tx, thread, id, run)?;
                if *role == "user" {
                    documents::queue::deliver(tx, thread, id)?;
                } else {
                    documents::queue::remove_of_message(tx, thread, id, run)?;
                }
                enqueue(tx, thread, id, run, role, at, attached, true)?;
                enqueue(tx, thread, id, run, role, at, &named(text), true)?;
                if !is_message_text(text) {
                    continue;
                }
                let rowid = alloc_rowid(tx, at)?;
                let bigrams = index_pairs(tx, rowid, text)?;
                tx.prepare_cached(
                    "INSERT INTO messages
                       (rowid, thread_id, message_id, role, created_at, text, indexed, run_id, cjk_bigrams)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
                )?
                .execute(params![rowid, thread, id, role, at, text, run, bigrams])?;
                tx.prepare_cached("INSERT INTO message_search (rowid, text) VALUES (?1, ?2)")?
                    .execute(params![rowid, text])?;
            }
        }
    }
    Ok(())
}

/// A person's input text that is a message: not empty and not the attachment-only placeholder.
pub(super) fn is_message_text(text: &str) -> bool {
    !text.trim().is_empty() && !rules::is_placeholder(text)
}

fn delete_message(conn: &Connection, thread: &str, id: &str, run: &str) -> SearchResult<()> {
    let old: Option<(i64, bool)> = conn
        .prepare_cached(
            "SELECT rowid, indexed FROM messages WHERE thread_id = ?1 AND message_id = ?2
               AND run_id = ?3",
        )?
        .query_row(params![thread, id, run], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if let Some((rowid, indexed)) = old {
        if indexed {
            conn.prepare_cached("DELETE FROM message_search WHERE rowid = ?1")?
                .execute([rowid])?;
        }
        conn.prepare_cached("DELETE FROM messages WHERE rowid = ?1")?
            .execute([rowid])?;
    }
    Ok(())
}

pub(super) fn delete_thread_rows(conn: &Connection, id: &str) -> SearchResult<()> {
    conn.prepare_cached(
        "DELETE FROM message_search WHERE rowid IN
           (SELECT rowid FROM messages WHERE thread_id = ?1 AND indexed = 1)",
    )?
    .execute([id])?;
    conn.prepare_cached("DELETE FROM messages WHERE thread_id = ?1")?
        .execute([id])?;
    documents::queue::remove_of_thread(conn, id)?;
    conn.prepare_cached("DELETE FROM threads WHERE thread_id = ?1")?
        .execute([id])?;
    Ok(())
}

impl SearchIndex {
    /// Index what an append wrote. Never fails the append (`goat.jsonl` is the source): an error
    /// is logged and the thread stays behind until the next append or start catches it up.
    pub fn appended(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        appended: &crate::store::Appended,
        delivered: &Delivered,
    ) {
        if let Err(why) = self.apply(store, id, &appended.card, Some(&appended.lines), delivered) {
            tracing::warn!(thread = %id, %why, "search index write failed");
        }
    }

    /// Bring one thread's rows up to its card: `lines` are the lines just written (None reads
    /// every line after what the index holds). Everything that reads the store (a gap, a blob)
    /// happens without the index lock, which appends of every thread share; a gap found under the
    /// lock is read after releasing it, then the write is tried again.
    pub(super) fn apply(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        card: &ThreadCard,
        lines: Option<&[LogLine]>,
        delivered: &Delivered,
    ) -> SearchResult<usize> {
        let mut prepared: Option<Vec<Prepared>> = match lines {
            Some(lines) => Some(prepare(store, id, lines, delivered)?),
            None => None,
        };
        // Set when `prepared` is this function's own read of every line after that seq: it is
        // whole even where its seqs skip (lines of event types this build does not know).
        let mut read_from: Option<u64> = None;
        for _ in 0..APPLY_ATTEMPTS {
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            // Checked against the live thread under the index lock, which a delete's
            // [SearchIndex::remove] also takes after the store deleted the thread: a write racing
            // a delete never leaves its rows behind, a delayed write of an older epoch (deleted and
            // made again under the same id) changes nothing, and an unreadable thread is an error.
            // The card columns are written from the live card (same epoch, the newest).
            let live = match store.card_checked(id).map_err(store_err)? {
                None => {
                    delete_thread_rows(&tx, id.as_str())?;
                    tx.commit()?;
                    return Ok(0);
                }
                Some(live) if live.epoch != card.epoch => return Ok(0),
                Some(live) => live,
            };
            let mut row = read_row(&tx, id.as_str())?;
            if row.as_ref().is_some_and(|r| r.epoch != card.epoch.as_str()) {
                // The thread was made again under the same id: its old rows go.
                delete_thread_rows(&tx, id.as_str())?;
                row = None;
            }
            let first = prepared.as_ref().and_then(|p| p.first()).map(|p| p.seq);
            let from = row.as_ref().map_or(0, |r| r.indexed_seq);
            let whole = read_from == Some(from);
            let missing_to = match (&row, &prepared) {
                (Some(r), Some(_)) if whole || first.is_none_or(|f| f <= r.indexed_seq + 1) => {
                    Some(r.missing_to)
                }
                (Some(r), _) if card.applied_seq <= r.indexed_seq => {
                    prepared = Some(Vec::new());
                    Some(r.missing_to)
                }
                (None, Some(_)) if whole || first.is_none_or(|f| f <= 1) => Some(0),
                // A thread the backfill has not reached: index what was written now, and leave
                // the lines before it to the backfill (no body read on the append path).
                (None, Some(_)) if !self.is_complete() => {
                    Some(first.unwrap_or(1).saturating_sub(1))
                }
                _ => None,
            };
            let Some(missing_to) = missing_to else {
                drop(tx);
                drop(conn);
                let lines = store.read_after(id, from).map_err(store_err)?;
                prepared = Some(prepare(store, id, &lines, delivered)?);
                read_from = Some(from);
                continue;
            };
            let mut indexed_seq = from;
            let mut count = 0;
            for item in prepared.take().unwrap_or_default() {
                if item.seq <= from {
                    continue;
                }
                apply_ops(&tx, id.as_str(), &item.at, &item.ops)?;
                indexed_seq = item.seq;
                count += 1;
            }
            // A whole read covered the card's lines, skipped ones included.
            if whole {
                indexed_seq = indexed_seq.max(card.applied_seq);
            }
            write_row(&tx, &live, indexed_seq, missing_to, row.map(|r| r.meta_seq))?;
            tx.commit()?;
            self.documents.wake_for(&conn);
            self.maybe_maintain_locked(&conn);
            return Ok(count);
        }
        Err(SearchError::Store(format!(
            "thread {id} kept changing while it was indexed"
        )))
    }

    /// Drop a deleted thread's rows.
    pub fn remove(&self, id: &ThreadId) {
        let conn = lock(&self.write);
        if let Err(why) = delete_thread_rows(&conn, id.as_str()) {
            tracing::warn!(thread = %id, %why, "search index delete failed");
        } else {
            self.maybe_maintain_locked(&conn);
        }
    }

    /// Replace every row of a thread by what its log says now, after a purge rewrote the log.
    pub(crate) fn replace_thread(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
    ) -> SearchResult<()> {
        delete_thread_rows(&lock(&self.write), id.as_str())?;
        self.reconcile_thread(store, id, 0)
    }

    /// Drop a deleted thread's rows unless the thread exists again: checked under the index lock,
    /// so a late delete never removes the rows of a thread made again under the same id. True
    /// when the rows went.
    pub(crate) fn remove_if_gone(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
    ) -> SearchResult<bool> {
        let conn = lock(&self.write);
        if store.card_checked(id).map_err(store_err)?.is_some() {
            return Ok(false);
        }
        delete_thread_rows(&conn, id.as_str())?;
        self.maybe_maintain_locked(&conn);
        Ok(true)
    }

    /// Bring one thread's rows up to its log from the lines after `after` (a write the indexer
    /// did not get, or a retry): only this thread is read, from there on (a gap before it is read
    /// as on the append path; a thread an incomplete index lacks keeps the lines before it for
    /// the backfill). A thread that is gone loses its rows.
    pub(crate) fn reconcile_thread(
        &self,
        store: &dyn ThreadStore,
        id: &ThreadId,
        after: u64,
    ) -> SearchResult<()> {
        let Some(card) = store.card_checked(id).map_err(store_err)? else {
            self.remove_if_gone(store, id)?;
            return Ok(());
        };
        let lines = store.read_after(id, after).map_err(store_err)?;
        self.apply(store, id, &card, Some(&lines), &Delivered::new())
            .map(|_| ())
    }

    /// Start-up catch-up: compare each card's `appliedSeq` with the index and read only threads
    /// the index is behind; rows of threads that are gone are removed. Reads no thread an
    /// up-to-date index holds, and none the index lacks while it is incomplete (the backfill's).
    pub fn catch_up(&self, store: &dyn ThreadStore) -> SearchResult<SyncReport> {
        let started = std::time::Instant::now();
        let cards = store.cards();
        let mut report = SyncReport {
            threads: cards.len(),
            ..SyncReport::default()
        };
        let rows: HashMap<String, (String, u64, u64)> = {
            let conn = lock(&self.write);
            if !self.is_complete() && cards.is_empty() {
                self.mark_complete(&conn, true)?;
            }
            let mut stmt = conn.prepare(
                "SELECT thread_id, epoch, min(indexed_seq, meta_seq), missing_to FROM threads",
            )?;
            // The lower of the two: a row is up to date only when its messages and its card
            // columns (title, status, ...) both reached the card's appliedSeq.
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, i64>(3)? as u64,
                    ),
                ))
            })?
            .collect::<Result<_, _>>()?
        };
        documents::queue::remove_orphans(&lock(&self.write))?;
        let complete = self.is_complete();
        let live: HashSet<&str> = cards.iter().map(|c| c.id.as_str()).collect();
        for gone in rows.keys().filter(|id| !live.contains(id.as_str())) {
            match self.remove_if_gone(store, &ThreadId::from(gone.as_str())) {
                Ok(true) => report.removed += 1,
                Ok(false) => {}
                Err(why) => {
                    report.failed += 1;
                    tracing::warn!(thread = %gone, %why, "search index delete failed");
                }
            }
        }
        for card in &cards {
            let row = rows.get(card.id.as_str());
            let lacking =
                row.is_none_or(|(epoch, _, missing)| *missing > 0 || epoch != card.epoch.as_str());
            let behind = row.is_some_and(|(_, seq, _)| *seq < card.applied_seq);
            if !complete && (lacking || behind) {
                // An incomplete index reads nothing before the first cards frame: the backfill
                // takes these threads (it queues the ones behind too).
                report.not_indexed += 1;
                continue;
            }
            if lacking {
                // A complete index lacking a thread (a failed backfill read, a crash between a
                // create and its index write): read it whole once.
                report.read += 1;
                if let Err(why) = self.backfill_thread(store, card) {
                    report.failed += 1;
                    tracing::warn!(thread = %card.id, %why, "search index catch-up failed");
                }
                continue;
            }
            if row.is_some_and(|(epoch, seq, _)| {
                epoch == card.epoch.as_str() && *seq >= card.applied_seq
            }) {
                continue;
            }
            report.read += 1;
            if let Err(why) = self.apply(store, &card.id, card, None, &Delivered::new()) {
                report.failed += 1;
                tracing::warn!(thread = %card.id, %why, "search index catch-up failed");
            }
        }
        if !complete {
            self.set_progress(Progress {
                indexed: report.threads - report.not_indexed,
                total: report.threads,
            });
        }
        if report.removed > 0 || report.read > 0 {
            self.maintain(true);
        }
        report.millis = started.elapsed().as_millis() as u64;
        Ok(report)
    }

    /// Rebuild from the thread folders (maintenance, on demand): empty the index, then backfill
    /// every thread now, most recently updated first. Appends keep indexing meanwhile.
    pub fn rebuild(&self, store: &dyn ThreadStore) -> SearchResult<Progress> {
        let _pass = lock(&self.pass);
        {
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            tx.execute_batch(DROP_PAIR_TRIGGER_SQL)?;
            tx.execute(
                "INSERT INTO message_search (message_search) VALUES ('delete-all')",
                [],
            )?;
            tx.execute(
                "INSERT INTO pair_search (pair_search) VALUES ('delete-all')",
                [],
            )?;
            tx.execute("DELETE FROM messages", [])?;
            tx.execute_batch(documents::queue::CLEAR)?;
            tx.execute_batch(PAIR_TRIGGER_SCHEMA)?;
            tx.execute("INSERT INTO meta(key, value) VALUES ('pairs_complete', '1') ON CONFLICT(key) DO UPDATE SET value='1'", [])?;
            tx.execute("DELETE FROM meta WHERE key = 'pairs_cursor'", [])?;
            tx.execute("DELETE FROM threads", [])?;
            self.mark_complete(&tx, false)?;
            tx.commit()?;
            self.pairs_complete.store(true, Ordering::SeqCst);
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        self.reset_backfill();
        while self.backfill_step_locked(store, &NoPressure, usize::MAX)? == Step::More {}
        self.maintain(true);
        Ok(lock(&self.backfill).progress)
    }
}

#[cfg(test)]
impl SearchIndex {
    /// A thread's message rowids (tests).
    pub fn rowids(&self, thread: &str) -> Vec<i64> {
        let conn = lock(&self.write);
        let mut stmt = conn
            .prepare("SELECT rowid FROM messages WHERE thread_id = ?1 ORDER BY rowid")
            .unwrap();
        stmt.query_map([thread], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every message's time, in rowid order (tests).
    pub fn times_in_rowid_order(&self) -> Vec<String> {
        let conn = lock(&self.write);
        let mut stmt = conn
            .prepare("SELECT created_at FROM messages ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}
