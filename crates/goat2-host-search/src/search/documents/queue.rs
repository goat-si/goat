//! The documents waiting to be read, their text rows, and the thread that reads them.
//!
//! The `documents` table has one row per file and message. A row is written in the transaction that
//! writes its message, and goes with the message's rows, so it is as complete as the message index:
//! what an append, a catch-up, a backfill or a rebuild covers. Its id is never used twice, so a text
//! that comes back after its row was replaced (a purge, a delete, a rebuild) is dropped.
//!
//! A document's text goes in pieces into tables shaped like the message tables (`document_text`,
//! `document_search`, `document_pairs`), so the same query reads both, and a long document never
//! uses up the limits of the message search. It is the text the file had when the message was read.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use goat2_contracts::{BlobRef, ThreadId};
use goat2_engine_api::external_volume::background_may_read;
use goat2_engine_api::fs_gate;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::helper::{DEADLINE, Input, Outcome, WorkerCommand, read_document};
use super::source::{BLOB, DocumentRef, FILE, open_inside};
use super::{DocumentFormat, MAX_INPUT_BYTES};
use crate::search::backfill::{self, Pressure};
use crate::search::{
    Delivered, ROWID_SLOTS, SearchIndex, SearchResult, lock, parse_us, prepare, read_row,
    rowid_base, rules, store_err,
};
use crate::store::{StoreError, ThreadStore};

pub(in crate::search) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS documents (
  -- Never used again after a delete (AUTOINCREMENT).
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  thread_id TEXT NOT NULL,
  message_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  source TEXT NOT NULL,
  name TEXT NOT NULL,
  format TEXT NOT NULL,
  role TEXT NOT NULL,
  created_at TEXT NOT NULL,
  -- The thread's epoch, so rows an older build left behind a purge are known ([remove_orphans]).
  epoch TEXT NOT NULL DEFAULT '',
  -- 0 its message is still queued, 1 to read, 2 in the index, 3 gave no text.
  state INTEGER NOT NULL,
  -- Counted before a read starts, so a file that ends the host is not read for ever.
  attempts INTEGER NOT NULL DEFAULT 0,
  text_bytes INTEGER NOT NULL DEFAULT 0,
  UNIQUE (thread_id, message_id, run_id, source)
);
CREATE INDEX IF NOT EXISTS documents_state ON documents (state, created_at);
-- Pieces of text, with the columns the message search reads (see `messages`).
CREATE TABLE IF NOT EXISTS document_text (
  rowid INTEGER PRIMARY KEY,
  document INTEGER NOT NULL,
  thread_id TEXT NOT NULL,
  message_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  role TEXT NOT NULL,
  created_at TEXT NOT NULL,
  name TEXT NOT NULL,
  text TEXT NOT NULL,
  indexed INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS document_text_document ON document_text (document);
CREATE VIRTUAL TABLE IF NOT EXISTS document_search USING fts5(
  text, content = '', contentless_delete = 1, tokenize = 'trigram remove_diacritics 1'
);
CREATE VIRTUAL TABLE IF NOT EXISTS document_pairs USING fts5(
  terms, content = '', contentless_delete = 1
);
-- Threads an earlier build indexed whose documents are queued; emptied when all are.
CREATE TABLE IF NOT EXISTS document_threads (thread_id TEXT PRIMARY KEY) WITHOUT ROWID;
";

/// The text indexes above, which [refill] fills again from `document_text`.
pub(in crate::search) const TEXT_INDEXES: [&str; 2] = ["document_search", "document_pairs"];

pub(in crate::search) fn refill(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let mut rows =
        tx.prepare("SELECT rowid, text FROM document_text WHERE indexed = 1 ORDER BY rowid")?;
    let mut rows = rows.query([])?;
    while let Some(row) = rows.next()? {
        index_text(tx, row.get(0)?, &row.get::<_, String>(1)?)?;
    }
    Ok(())
}

/// Empties every table above (a rebuild).
pub(in crate::search) const CLEAR: &str = "
INSERT INTO document_search (document_search) VALUES ('delete-all');
INSERT INTO document_pairs (document_pairs) VALUES ('delete-all');
DELETE FROM document_text;
DELETE FROM documents;
DELETE FROM document_threads;
";

/// Clears what deleted rows left in the index segments (a purge).
pub(in crate::search) const OPTIMIZE: &str = "
INSERT INTO document_search (document_search) VALUES ('optimize');
INSERT INTO document_pairs (document_pairs) VALUES ('optimize');
";

const WAITING: i64 = 0;
const TO_READ: i64 = 1;
const INDEXED: i64 = 2;
const NO_TEXT: i64 = 3;

/// Reads of one file before it is given up.
const MAX_ATTEMPTS: i64 = 2;
/// Text of all documents in the index. Past it, further files are left out.
const MAX_INDEXED_BYTES: i64 = 256 * 1024 * 1024;
/// Characters of one piece, and how many the next one repeats, so a phrase across the cut is found.
const PIECE_CHARS: usize = 16_000;
const OVERLAP_CHARS: usize = 200;
/// Pause between two files.
const GAP: Duration = Duration::from_millis(25);
/// How often a paused reader looks at the pressure again.
const PAUSE_RECHECK: Duration = Duration::from_secs(2);
/// The pauses before a document is tried again: after a read without an answer, or one that could not
/// happen. After the last one it waits for the next start.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(60 * 60),
];
/// After an index error.
const ERROR_BACKOFF: Duration = Duration::from_secs(10);
/// `meta` key: the documents of threads an earlier build indexed are queued.
const META_QUEUED: &str = "documents_queued";

/// What the index and its document thread share.
#[derive(Default)]
pub(in crate::search) struct Documents {
    reader: Mutex<Option<Reader>>,
    signal: Mutex<Signal>,
    changed: Condvar,
}

#[derive(Clone)]
struct Reader {
    command: WorkerCommand,
    pressure: Arc<dyn Pressure>,
}

#[derive(Default)]
struct Signal {
    stop: bool,
    /// Something may be waiting since the thread last looked.
    woken: bool,
}

impl Documents {
    /// New rows were committed (or the index became complete): look again.
    pub(in crate::search) fn wake(&self) {
        lock(&self.signal).woken = true;
        self.changed.notify_all();
    }

    /// [Documents::wake] when a committed write left something to read.
    pub(in crate::search) fn wake_for(&self, conn: &Connection) {
        let waiting = conn
            .prepare_cached("SELECT 1 FROM documents WHERE state = ?1 LIMIT 1")
            .and_then(|mut stmt| stmt.exists([TO_READ]));
        if !matches!(waiting, Ok(false)) {
            self.wake();
        }
    }

    fn stopped(&self) -> bool {
        lock(&self.signal).stop
    }

    pub(super) fn stop(&self) {
        lock(&self.signal).stop = true;
        self.changed.notify_all();
    }

    /// Waits until [Documents::wake] or a stop, at most until something put off is `due`.
    pub(super) fn wait_for_work(&self, due: Option<Duration>) {
        let signal = lock(&self.signal);
        let nothing = |s: &mut Signal| !s.stop && !s.woken;
        let mut signal = match due {
            Some(due) => {
                self.changed
                    .wait_timeout_while(signal, due, nothing)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0
            }
            None => self
                .changed
                .wait_while(signal, nothing)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        };
        signal.woken = false;
    }

    /// Waits this long, or until a stop.
    fn pause(&self, time: Duration) {
        let _ = self
            .changed
            .wait_timeout_while(lock(&self.signal), time, |s| !s.stop);
    }
}

/// Queues the files a message carries, read once `delivered`.
#[allow(clippy::too_many_arguments)] // reason: the columns of one row
pub(in crate::search) fn enqueue(
    tx: &Transaction<'_>,
    thread: &str,
    message: &str,
    run: &str,
    role: &str,
    at: &str,
    documents: &[DocumentRef],
    delivered: bool,
) -> SearchResult<()> {
    let mut stmt = tx.prepare_cached(
        "INSERT OR IGNORE INTO documents
           (thread_id, message_id, run_id, source, name, format, role, created_at, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for document in documents {
        stmt.execute(params![
            thread,
            message,
            run,
            document.source,
            document.name,
            document.format.as_str(),
            role,
            at,
            if delivered { TO_READ } else { WAITING },
        ])?;
    }
    Ok(())
}

/// A queued input reached the engine: its files are read now.
pub(in crate::search) fn deliver(
    tx: &Transaction<'_>,
    thread: &str,
    message: &str,
) -> SearchResult<()> {
    tx.prepare_cached(
        "UPDATE documents SET state = ?3
         WHERE thread_id = ?1 AND message_id = ?2 AND run_id = '' AND state = ?4",
    )?
    .execute(params![thread, message, TO_READ, WAITING])?;
    Ok(())
}

/// A queued input was cancelled: its files never were part of the thread.
pub(in crate::search) fn cancel(
    tx: &Transaction<'_>,
    thread: &str,
    message: &str,
) -> SearchResult<()> {
    tx.prepare_cached(
        "DELETE FROM documents
         WHERE thread_id = ?1 AND message_id = ?2 AND run_id = '' AND state = ?3",
    )?
    .execute(params![thread, message, WAITING])?;
    Ok(())
}

/// A message is replaced by a newer copy: what its old text named goes.
pub(in crate::search) fn remove_of_message(
    tx: &Transaction<'_>,
    thread: &str,
    message: &str,
    run: &str,
) -> SearchResult<()> {
    let ids: Vec<i64> = tx
        .prepare_cached(
            "SELECT id FROM documents WHERE thread_id = ?1 AND message_id = ?2 AND run_id = ?3",
        )?
        .query_map(params![thread, message, run], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        remove_pieces(tx, id)?;
        tx.prepare_cached("DELETE FROM documents WHERE id = ?1")?
            .execute([id])?;
    }
    Ok(())
}

fn remove_pieces(conn: &Connection, document: i64) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM document_search WHERE rowid IN
           (SELECT rowid FROM document_text WHERE document = ?1)",
        "DELETE FROM document_pairs WHERE rowid IN
           (SELECT rowid FROM document_text WHERE document = ?1)",
        "DELETE FROM document_text WHERE document = ?1",
    ] {
        conn.prepare_cached(sql)?.execute([document])?;
    }
    Ok(())
}

/// The thread's documents and their text go.
pub(in crate::search) fn remove_of_thread(conn: &Connection, thread: &str) -> rusqlite::Result<()> {
    let ids: Vec<i64> = conn
        .prepare_cached("SELECT id FROM documents WHERE thread_id = ?1")?
        .query_map([thread], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        remove_pieces(conn, id)?;
    }
    conn.prepare_cached("DELETE FROM documents WHERE thread_id = ?1")?
        .execute([thread])?;
    Ok(())
}

/// Records the thread's epoch on its new documents, in the write that brings its row up to date.
pub(in crate::search) fn set_epoch(
    conn: &Connection,
    thread: &str,
    epoch: &str,
) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE documents SET epoch = ?2 WHERE thread_id = ?1 AND epoch = ''")?
        .execute([thread, epoch])?;
    Ok(())
}

/// Documents of a thread that an older build, which does not know these tables, deleted or purged
/// (which gives it a new epoch).
pub(in crate::search) fn remove_orphans(conn: &Connection) -> rusqlite::Result<()> {
    let gone: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT thread_id FROM documents
             WHERE NOT EXISTS (SELECT 1 FROM threads AS t
               WHERE t.thread_id = documents.thread_id AND t.epoch = documents.epoch)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for thread in gone {
        remove_of_thread(conn, &thread)?;
    }
    Ok(())
}

/// At open: a new index gets its documents with its messages; one from before this table queues
/// them once ([SearchIndex::queue_earlier]).
pub(in crate::search) fn mark_new_index(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES (?1, '1')",
        [META_QUEUED],
    )?;
    Ok(())
}

/// The files a whole log leaves for its thread's messages (the backfill's replay).
pub(in crate::search) struct Carried {
    pub(in crate::search) message: String,
    pub(in crate::search) run: String,
    pub(in crate::search) role: &'static str,
    pub(in crate::search) at: String,
    pub(in crate::search) documents: Vec<DocumentRef>,
    pub(in crate::search) delivered: bool,
}

pub(in crate::search) fn enqueue_all(
    tx: &Transaction<'_>,
    thread: &str,
    carried: &[Carried],
) -> SearchResult<()> {
    for c in carried {
        enqueue(
            tx,
            thread,
            &c.message,
            &c.run,
            c.role,
            &c.at,
            &c.documents,
            c.delivered,
        )?;
    }
    Ok(())
}

/// One document taken from the queue.
struct Job {
    id: i64,
    thread: ThreadId,
    source: String,
    format: Option<DocumentFormat>,
    /// It was tried often enough, or the index holds enough document text.
    give_up: bool,
}

impl SearchIndex {
    /// Sets how documents are read, before the store that indexes into this index is made. Without
    /// this call the command [super::install_self_exec_worker] registered is used.
    pub fn set_document_worker(&self, command: WorkerCommand, pressure: Arc<dyn Pressure>) {
        *lock(&self.documents.reader) = Some(Reader { command, pressure });
    }

    /// Starts the thread that reads documents; None when this process has no worker to read them.
    pub(in crate::search) fn start_documents(
        self: &Arc<Self>,
        store: Arc<dyn ThreadStore>,
    ) -> Option<std::thread::JoinHandle<()>> {
        let reader = lock(&self.documents.reader).clone().or_else(|| {
            super::installed_worker_command().map(|command| Reader {
                command: command.clone(),
                pressure: Arc::new(backfill::LoadPressure),
            })
        })?;
        lock(&self.documents.signal).stop = false;
        let index = self.clone();
        let spawned = std::thread::Builder::new()
            .name("search-documents".into())
            .spawn(move || index.run_documents(&*store, &reader));
        match spawned {
            Ok(handle) => Some(handle),
            Err(why) => {
                tracing::warn!(%why, "document search did not start");
                None
            }
        }
    }

    /// Makes the document thread end: a running worker process is killed within a moment.
    pub(in crate::search) fn stop_documents(&self) {
        self.documents.stop();
    }

    fn run_documents(&self, store: &dyn ThreadStore, reader: &Reader) {
        backfill::lower_thread_priority();
        let documents = &self.documents;
        let mut earlier = Earlier::default();
        let mut later = Later::default();
        while !documents.stopped() {
            match self.document_step(store, reader, &mut earlier, &mut later) {
                Ok(Next::More) => documents.pause(GAP),
                Ok(Next::Paused) => documents.pause(PAUSE_RECHECK),
                Ok(Next::Idle) => documents.wait_for_work(later.next_due()),
                Err(why) => {
                    tracing::warn!(%why, "document search error");
                    documents.pause(ERROR_BACKOFF);
                }
            }
        }
    }

    /// Reads one document, or queues one earlier thread's documents when none waits.
    fn document_step(
        &self,
        store: &dyn ThreadStore,
        reader: &Reader,
        earlier: &mut Earlier,
        later: &mut Later,
    ) -> SearchResult<Next> {
        later.now = Some(Instant::now());
        let earlier_left = self.has_earlier(earlier)?;
        if !earlier_left && !self.has_document(later)? {
            return Ok(Next::Idle);
        }
        if !reader.pressure.ok() {
            return Ok(Next::Paused);
        }
        let Some(job) = self.take_document(later)? else {
            self.queue_earlier(store, earlier)?;
            return Ok(Next::More);
        };
        if job.give_up {
            self.finish_document(&job, None)?;
            return Ok(Next::More);
        }
        match self.read_job(store, reader, &job) {
            Outcome::Text { text, truncated } => {
                tracing::debug!(thread = %job.thread, bytes = text.len(), truncated, "document indexed");
                self.finish_document(&job, Some(&text))?;
            }
            Outcome::Refused(why) => {
                tracing::debug!(thread = %job.thread, %why, "document has no text");
                self.finish_document(&job, None)?;
            }
            // Left in the queue: its attempt is counted.
            Outcome::Failed(why) => {
                tracing::warn!(thread = %job.thread, %why, "document not read");
                later.put_off(job.id);
            }
            Outcome::Unavailable(why) => {
                tracing::warn!(thread = %job.thread, %why, "document cannot be read now");
                self.untake_document(job.id)?;
                later.put_off(job.id);
            }
            Outcome::Stopped => self.untake_document(job.id)?,
        }
        Ok(Next::More)
    }

    /// Whether earlier threads are left to look at, once the backfill, which queues what it reads, is
    /// done.
    fn has_earlier(&self, earlier: &Earlier) -> SearchResult<bool> {
        if earlier.done || !self.is_complete() {
            return Ok(false);
        }
        let queued = lock(&self.write)
            .prepare_cached("SELECT 1 FROM meta WHERE key = ?1")?
            .exists([META_QUEUED])?;
        Ok(!queued)
    }

    fn has_document(&self, later: &Later) -> SearchResult<bool> {
        Ok(next_document(&lock(&self.write), later)?.is_some())
    }

    /// The newest document to read, with this attempt counted.
    fn take_document(&self, later: &Later) -> SearchResult<Option<Job>> {
        let conn = lock(&self.write);
        let Some((mut job, attempts)) = next_document(&conn, later)? else {
            return Ok(None);
        };
        let held: i64 = conn
            .prepare_cached("SELECT coalesce(sum(text_bytes), 0) FROM documents WHERE state = ?1")?
            .query_row([INDEXED], |r| r.get(0))?;
        job.give_up = attempts >= MAX_ATTEMPTS || held >= MAX_INDEXED_BYTES;
        conn.prepare_cached("UPDATE documents SET attempts = attempts + 1 WHERE id = ?1")?
            .execute([job.id])?;
        Ok(Some(job))
    }

    /// The host stopped during the read: the attempt does not count.
    fn untake_document(&self, id: i64) -> SearchResult<()> {
        lock(&self.write)
            .prepare_cached("UPDATE documents SET attempts = attempts - 1 WHERE id = ?1")?
            .execute([id])?;
        Ok(())
    }

    fn read_job(&self, store: &dyn ThreadStore, reader: &Reader, job: &Job) -> Outcome {
        let Some(format) = job.format else {
            return Outcome::Refused("unknown format".into());
        };
        let input = if let Some(path) = job.source.strip_prefix(BLOB) {
            read_attachment(store, &job.thread, path)
        } else if let Some(path) = job.source.strip_prefix(FILE) {
            open_named(store, &job.thread, path, &|| self.documents.stopped())
        } else {
            Err(Outcome::Refused("unknown source".into()))
        };
        match input {
            Ok(input) => read_document(&reader.command, format, input, DEADLINE, &|| {
                self.documents.stopped()
            }),
            Err(outcome) => outcome,
        }
    }

    /// Puts the text of a read document in the index, or marks that it has none. Nothing is written
    /// when the row went meanwhile (its thread or message was deleted or replaced).
    fn finish_document(&self, job: &Job, text: Option<&str>) -> SearchResult<()> {
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        let row = tx
            .query_row(
                "UPDATE documents SET state = ?2, text_bytes = ?3 WHERE id = ?1 AND state = ?4
                 RETURNING thread_id, message_id, run_id, name, role, created_at",
                params![
                    job.id,
                    if text.is_some() { INDEXED } else { NO_TEXT },
                    text.map_or(0, str::len) as i64,
                    TO_READ
                ],
                |r| {
                    Ok(Row {
                        thread: r.get(0)?,
                        message: r.get(1)?,
                        run: r.get(2)?,
                        name: r.get(3)?,
                        role: r.get(4)?,
                        at: r.get(5)?,
                    })
                },
            )
            .optional()?;
        if let (Some(row), Some(text)) = (row, text) {
            remove_pieces(&tx, job.id)?;
            // Last to first: rows are found newest first, so the first match in the file is shown.
            for piece in pieces(&rules::indexed_text(text)).into_iter().rev() {
                insert_piece(&tx, job.id, &row, piece)?;
            }
        }
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(())
    }

    /// Queues the documents of one thread an earlier build indexed, newest thread first. Each thread is
    /// recorded, so a restart goes on where this stopped, and one that cannot be read is alone in
    /// being tried again after the next start.
    fn queue_earlier(&self, store: &dyn ThreadStore, earlier: &mut Earlier) -> SearchResult<()> {
        if earlier.queue.is_none() {
            let done: HashSet<String> = lock(&self.write)
                .prepare_cached("SELECT thread_id FROM document_threads")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let mut cards = store.cards();
            cards.retain(|card| !done.contains(card.id.as_str()));
            cards.sort_by_key(|card| parse_us(&card.updated_at));
            earlier.queue = Some(cards.into_iter().map(|card| card.id).collect());
        }
        let Some(id) = earlier.queue.as_mut().and_then(Vec::pop) else {
            earlier.done = true;
            if !earlier.failed {
                let conn = lock(&self.write);
                mark_new_index(&conn)?;
                conn.execute("DELETE FROM document_threads", [])?;
            }
            return Ok(());
        };
        match self.queue_thread(store, &id) {
            Ok(()) => {
                lock(&self.write)
                    .prepare_cached("INSERT OR IGNORE INTO document_threads VALUES (?1)")?
                    .execute([id.as_str()])?;
            }
            Err(why) => {
                tracing::debug!(thread = %id, %why, "earlier documents not queued");
                earlier.failed = true;
            }
        }
        Ok(())
    }

    fn queue_thread(&self, store: &dyn ThreadStore, id: &ThreadId) -> SearchResult<()> {
        for _ in 0..4 {
            let Some(card) = store.card_checked(id).map_err(store_err)? else {
                return Ok(());
            };
            let head = store.last_seq(id).unwrap_or(0);
            let lines = store.read_after(id, 0).map_err(store_err)?;
            let covered = lines.last().map_or(0, |line| line.seq).max(head);
            let items = prepare(store, id, &lines, &Delivered::new())?;
            let carried = backfill::simulate(&items).1;
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            let Some(row) = read_row(&tx, id.as_str())?.filter(|r| r.epoch == card.epoch.as_str())
            else {
                return Ok(());
            };
            // Lines written since the read may have delivered or cancelled an input: read again.
            if row.indexed_seq > covered {
                continue;
            }
            enqueue_all(&tx, id.as_str(), &carried)?;
            set_epoch(&tx, id.as_str(), &row.epoch)?;
            tx.commit()?;
            return Ok(());
        }
        Err(store_err(format!("thread {id} kept changing")))
    }
}

/// The bytes of an attachment, from `<size>:<path in the thread folder>`.
fn read_attachment(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    source: &str,
) -> Result<Input, Outcome> {
    let unknown = || Outcome::Refused("unreadable source".into());
    let (size, path) = source.split_once(':').ok_or_else(unknown)?;
    let blob = BlobRef {
        path: path.to_owned(),
        size_bytes: size.parse().map_err(|_| unknown())?,
    };
    store
        .read_blob_bounded(thread, &blob, MAX_INPUT_BYTES)
        .map(Input::Bytes)
        .map_err(|why| match why {
            StoreError::Io(why) => of_io(&why),
            why => Outcome::Refused(why.to_string()),
        })
}

/// What a failed open or read says: about the file itself, or only about this moment.
fn of_io(why: &std::io::Error) -> Outcome {
    use std::io::ErrorKind;
    match why.kind() {
        ErrorKind::NotFound
        | ErrorKind::NotADirectory
        | ErrorKind::PermissionDenied
        | ErrorKind::InvalidData
        | ErrorKind::InvalidInput
        | ErrorKind::InvalidFilename
        | ErrorKind::IsADirectory => Outcome::Refused(why.to_string()),
        _ => Outcome::Unavailable(why.to_string()),
    }
}

fn insert_piece(tx: &Transaction<'_>, document: i64, row: &Row, piece: &str) -> SearchResult<()> {
    // As a message's rowid, it is the message's time, so newer documents are found first.
    let mut rowid = rowid_base(&row.at);
    let taken: Option<i64> = tx
        .prepare_cached(
            "SELECT max(rowid) FROM document_text WHERE rowid >= ?1 AND rowid < ?1 + ?2",
        )?
        .query_row([rowid, ROWID_SLOTS], |r| r.get(0))?;
    if let Some(taken) = taken {
        rowid = taken + 1;
    }
    let mut used = tx.prepare_cached("SELECT 1 FROM document_text WHERE rowid = ?1")?;
    while used.exists([rowid])? {
        rowid += 1;
    }
    tx.prepare_cached(
        "INSERT INTO document_text
           (rowid, document, thread_id, message_id, run_id, role, created_at, name, text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?
    .execute(params![
        rowid,
        document,
        row.thread,
        row.message,
        row.run,
        row.role,
        row.at,
        row.name,
        piece,
    ])?;
    index_text(tx, rowid, piece)?;
    Ok(())
}

/// Puts the text of one `document_text` row in both text indexes.
fn index_text(tx: &Transaction<'_>, rowid: i64, text: &str) -> rusqlite::Result<()> {
    tx.prepare_cached("INSERT INTO document_search (rowid, text) VALUES (?1, ?2)")?
        .execute(params![rowid, text])?;
    let pairs = rules::pair_terms(text);
    if !pairs.is_empty() {
        tx.prepare_cached("INSERT INTO document_pairs (rowid, terms) VALUES (?1, ?2)")?
            .execute(params![rowid, pairs])?;
    }
    Ok(())
}

/// The columns a document's text rows take from it.
struct Row {
    thread: String,
    message: String,
    run: String,
    name: String,
    role: String,
    at: String,
}

enum Next {
    More,
    Paused,
    Idle,
}

/// Documents that are not tried before a time, in memory only: a start tries them all.
#[derive(Default)]
struct Later {
    tried: HashMap<i64, (usize, Option<Instant>)>,
    /// When the current step looked at the clock. One time for the whole step: a document that
    /// becomes due during it is either taken or waited for.
    now: Option<Instant>,
}

impl Later {
    fn put_off(&mut self, id: i64) {
        let (tries, due) = self.tried.entry(id).or_default();
        *due = RETRY_DELAYS
            .get(*tries)
            .map(|delay| Instant::now() + *delay);
        *tries += 1;
    }

    fn holds(&self, id: i64) -> bool {
        self.tried
            .get(&id)
            .is_some_and(|(_, due)| due.is_none_or(|due| Some(due) > self.now))
    }

    /// How long until the next one is due.
    fn next_due(&self) -> Option<Duration> {
        self.tried
            .values()
            .filter_map(|(_, due)| *due)
            .filter(|due| Some(*due) > self.now)
            .min()
            .map(|due| due.saturating_duration_since(Instant::now()))
    }
}

/// The newest document to read that is not put off, and how often it was tried.
fn next_document(conn: &Connection, later: &Later) -> SearchResult<Option<(Job, i64)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, thread_id, source, format, attempts FROM documents
         WHERE state = ?1 ORDER BY created_at DESC, id",
    )?;
    let mut rows = stmt.query([TO_READ])?;
    while let Some(r) = rows.next()? {
        let id = r.get(0)?;
        if later.holds(id) {
            continue;
        }
        let job = Job {
            id,
            thread: ThreadId::new(r.get::<_, String>(1)?),
            source: r.get(2)?,
            format: DocumentFormat::parse(&r.get::<_, String>(3)?),
            give_up: false,
        };
        return Ok(Some((job, r.get(4)?)));
    }
    Ok(None)
}

/// The pass over threads an earlier build indexed.
#[derive(Default)]
struct Earlier {
    /// Threads left, the next one last.
    queue: Option<Vec<ThreadId>>,
    failed: bool,
    done: bool,
}

/// Opens a file a message names. This runs for nobody, so it leaves an external volume alone until macOS allows it, and the
/// folder check bounds the open: a lost network folder can hold a call for minutes.
pub(super) fn open_named(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    path: &str,
    stopped: &dyn Fn() -> bool,
) -> Result<Input, Outcome> {
    let card = store
        .card_checked(thread)
        .map_err(|why| Outcome::Unavailable(why.to_string()))?
        .ok_or_else(|| Outcome::Refused("the thread is gone".into()))?;
    let root = card.resolved_cwd().to_owned();
    let home = goat2_engine_api::home::home_dir();
    let path = path.to_owned();
    let file = Path::new(&root).join(&path);
    // The file is looked at only when it is named inside the folder. A link on the way can lead to another volume.
    if !background_may_read(Path::new(&root))
        || (file.starts_with(&root) && !background_may_read(&file))
    {
        let why = "macOS has not allowed GOAT to read this volume";
        return Err(Outcome::Unavailable(why.into()));
    }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("document-open".into())
        .spawn(move || {
            // The folder first, then what is in it under its own name: a link in the project can lead to a disk that
            // hangs, and that says nothing about the folder the thread works in.
            let folder = Path::new(&root).to_path_buf();
            let entry = file.strip_prefix(&root).ok().and_then(|f| f.iter().next());
            let entry = entry.map_or_else(|| folder.clone(), |name| folder.join(name));
            let look = folder.clone();
            let opened = fs_gate::probe_blocking(&folder, move || look.is_dir()).and_then(|_| {
                fs_gate::probe_blocking(entry, move || {
                    open_inside(Path::new(&root), &path, home.as_deref())
                })
            });
            let _ = tx.send(opened);
        })
        .map_err(|why| Outcome::Unavailable(why.to_string()))?;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(opened)) => return opened.map(Input::File).map_err(|why| of_io(&why)),
            Ok(Err(why)) => return Err(Outcome::Unavailable(why.to_string())),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Outcome::Unavailable("the open was lost".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) if stopped() => return Err(Outcome::Stopped),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Cuts a text into pieces of at most [PIECE_CHARS] characters, at a space when one is near.
fn pieces(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((end, _)) = rest.char_indices().nth(PIECE_CHARS) {
        let cut = rest[..end]
            .rfind(char::is_whitespace)
            .filter(|at| *at > end / 2)
            .unwrap_or(end);
        out.push(&rest[..cut]);
        let next = rest[..cut]
            .char_indices()
            .rev()
            .nth(OVERLAP_CHARS - 1)
            .map_or(cut, |(at, _)| at);
        rest = &rest[next..];
    }
    out.push(rest);
    out
}

#[cfg(test)]
impl SearchIndex {
    /// Takes the next document and hands `text` in as what it holds (tests).
    pub(super) fn finish_next_document(&self, text: &str) {
        self.finish_next_document_after(text, || {});
    }

    /// The same, with `meanwhile` happening during the read (tests).
    pub(super) fn finish_next_document_after(&self, text: &str, meanwhile: impl FnOnce()) {
        let job = self.take_document(&Later::default()).unwrap().unwrap();
        meanwhile();
        self.finish_document(&job, Some(text)).unwrap();
    }

    /// Takes the next document and says whether it is given up (tests).
    pub(super) fn take_for_test(&self) -> Option<bool> {
        self.take_document(&Later::default())
            .unwrap()
            .map(|job| job.give_up)
    }

    /// Runs one step of the document thread with a worker that cannot start, and says whether the
    /// document is put off and how often it counts as tried (tests).
    pub(super) fn step_without_worker(&self, store: &dyn ThreadStore) -> (bool, i64) {
        let reader = Reader {
            command: WorkerCommand {
                program: "/no/such/program".into(),
                args: Vec::new(),
            },
            pressure: Arc::new(backfill::NoPressure),
        };
        let mut later = Later::default();
        let mut earlier = Earlier {
            done: true,
            ..Earlier::default()
        };
        self.document_step(store, &reader, &mut earlier, &mut later)
            .unwrap();
        let attempts = lock(&self.write)
            .query_row("SELECT attempts FROM documents WHERE state = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let idle = self
            .document_step(store, &reader, &mut earlier, &mut later)
            .unwrap();
        let waits = later.next_due().is_some_and(|due| due <= RETRY_DELAYS[0]);
        (matches!(idle, Next::Idle) && waits, attempts)
    }

    /// Runs the whole pass over earlier threads (tests).
    pub(super) fn queue_all_earlier(&self, store: &dyn ThreadStore) {
        let mut earlier = Earlier::default();
        while !earlier.done {
            self.queue_earlier(store, &mut earlier).unwrap();
        }
    }

    /// The states of a thread's documents, by source (tests).
    pub(in crate::search) fn document_states(&self, thread: &str) -> Vec<(String, i64)> {
        let conn = lock(&self.write);
        let mut stmt = conn
            .prepare("SELECT source, state FROM documents WHERE thread_id = ?1 ORDER BY source")
            .unwrap();
        stmt.query_map([thread], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Text pieces of documents in the whole index (tests).
    pub(in crate::search) fn document_pieces(&self) -> i64 {
        lock(&self.write)
            .query_row("SELECT count(*) FROM document_text", [], |r| r.get(0))
            .unwrap()
    }
}
