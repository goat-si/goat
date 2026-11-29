//! Background backfill of an incomplete index (owner decision 2026-11-29): a new, emptied or
//! unreadable `search.sqlite` next to existing threads.
//!
//! - It starts only once the first cards frame went out ([crate::api::WsHost::cards_caught_up]),
//!   so the start-up budget is untouched; nothing reads a thread body before.
//! - Most recently updated threads first: those are what people search for.
//! - Low priority: a background thread at the OS's lowest priority, a few threads per batch, and
//!   a pause while host pressure is not ok ([Pressure]). Each thread's body is read once.
//! - Appends keep indexing meanwhile; a thread an append reaches first keeps those rows and the
//!   backfill adds only what it lacks.
//! - Searches answer `index_complete: false` with [Progress] until it ends.
//! - Resumable: a done thread has a `threads` row with nothing missing, so a restart rebuilds the
//!   queue from the threads still lacking.
//!
//! A backfilled thread's messages get rowids below every row already there, in message order, so
//! rowid order stays recency order (appends above all, newer threads above older ones), which
//! the newest-first limits rely on (ThreadSearch.ts:103-110).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};
use std::time::Duration;

use goat2_contracts::{ThreadCard, ThreadId};
use rusqlite::params;

use super::{
    Op, Progress, SearchIndex, SearchResult, delete_thread_rows, lock, ops_of, parse_ms, read_row,
    store_err, write_row,
};
use crate::store::ThreadStore;

/// Threads per batch.
pub const BATCH: usize = 8;
/// Pause between batches.
const BATCH_GAP: Duration = Duration::from_millis(25);
/// How often a paused backfill looks at the pressure again.
const PAUSE_RECHECK: Duration = Duration::from_secs(2);
/// After an index error.
const ERROR_BACKOFF: Duration = Duration::from_secs(10);

/// Whether background work may run now.
pub trait Pressure: Send + Sync {
    fn ok(&self) -> bool;
}

/// Always ok (an on-demand rebuild).
pub struct NoPressure;

impl Pressure for NoPressure {
    fn ok(&self) -> bool {
        true
    }
}

/// Load per core below v1's default `elevatedLoadPerCore` 1.5 (packages/contracts/src/
/// hostPressure.ts:112; load per core = one-minute load average / CPU count, pressureModel.ts:
/// 94-97). The GOAT 2 host has no pressure monitor yet; this gate is replaced by its level (ok /
/// elevated / critical) when one lands. Unknown load counts as ok.
pub struct LoadPressure;

/// v1 `elevatedLoadPerCore` default.
pub const ELEVATED_LOAD_PER_CORE: f64 = 1.5;

impl Pressure for LoadPressure {
    fn ok(&self) -> bool {
        load_per_core().is_none_or(|load| load < ELEVATED_LOAD_PER_CORE)
    }
}

fn load_per_core() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut avg = [0f64; 3];
        // SAFETY: getloadavg writes at most 3 doubles into the array it is given.
        if unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) } < 1 {
            return None;
        }
        let cpus = std::thread::available_parallelism().ok()?.get() as f64;
        Some(avg[0] / cpus)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// What a backfill step left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// More threads to index.
    More,
    /// Host pressure is not ok: try again later.
    Paused,
    /// The index is complete.
    Done,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    started: bool,
    queue: Option<VecDeque<ThreadId>>,
    pub(super) progress: Progress,
}

/// A message as the whole log leaves it.
struct SimMessage {
    id: String,
    role: &'static str,
    at: String,
    text: String,
    indexed: bool,
    gone: bool,
}

impl SearchIndex {
    /// Backfill progress while the index is incomplete.
    pub fn progress(&self) -> Option<Progress> {
        (!self.is_complete()).then(|| lock(&self.backfill).progress)
    }

    pub(crate) fn set_progress(&self, progress: Progress) {
        lock(&self.backfill).progress = progress;
    }

    pub(crate) fn reset_backfill(&self) {
        lock(&self.backfill).queue = None;
    }

    /// Index up to `batch` threads the index lacks, newest first, stopping as soon as host
    /// pressure is not ok.
    pub fn backfill_step(
        &self,
        store: &dyn ThreadStore,
        pressure: &dyn Pressure,
        batch: usize,
    ) -> SearchResult<Step> {
        if self.is_complete() {
            return Ok(Step::Done);
        }
        self.ensure_queue(store)?;
        let mut done = 0;
        while done < batch {
            if !pressure.ok() {
                return Ok(Step::Paused);
            }
            let next = lock(&self.backfill)
                .queue
                .as_mut()
                .and_then(|q| q.pop_front());
            let Some(id) = next else { break };
            if let Some(card) = store.card(&id)
                && let Err(why) = self.backfill_thread(store, &card)
            {
                // Left out; the catch-up at the next start reads it (the index is complete then).
                tracing::warn!(thread = %id, %why, "search backfill skipped a thread");
            }
            let mut state = lock(&self.backfill);
            state.progress.indexed = (state.progress.indexed + 1).min(state.progress.total);
            done += 1;
        }
        let empty = lock(&self.backfill)
            .queue
            .as_ref()
            .is_none_or(|q| q.is_empty());
        if empty {
            self.mark_complete(&lock(&self.write), true)?;
            return Ok(Step::Done);
        }
        Ok(Step::More)
    }

    /// The threads still lacking, most recently updated first.
    fn ensure_queue(&self, store: &dyn ThreadStore) -> SearchResult<()> {
        if lock(&self.backfill).queue.is_some() {
            return Ok(());
        }
        let mut cards = store.cards();
        cards.sort_by(|a, b| {
            parse_ms(&b.updated_at)
                .cmp(&parse_ms(&a.updated_at))
                .then_with(|| b.id.as_str().cmp(a.id.as_str()))
        });
        let rows: HashMap<String, (String, i64)> = {
            let conn = lock(&self.write);
            let mut stmt = conn.prepare("SELECT thread_id, epoch, missing_to FROM threads")?;
            stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<Result<_, _>>()?
        };
        let total = cards.len();
        let queue: VecDeque<ThreadId> = cards
            .into_iter()
            .filter(|card| {
                rows.get(card.id.as_str())
                    .is_none_or(|(epoch, missing)| *missing > 0 || epoch != card.epoch.as_str())
            })
            .map(|card| card.id)
            .collect();
        let mut state = lock(&self.backfill);
        state.progress = Progress {
            indexed: total - queue.len(),
            total,
        };
        state.queue = Some(queue);
        Ok(())
    }

    /// Read one thread once and add the messages the index lacks.
    fn backfill_thread(&self, store: &dyn ThreadStore, card: &ThreadCard) -> SearchResult<()> {
        let id = &card.id;
        // The body read happens before the index lock, so appends are never held up by it.
        let lines = store.read_after(id, 0).map_err(store_err)?;
        let last = lines.last().map_or(0, |l| l.seq);
        let mut messages: Vec<SimMessage> = Vec::new();
        let mut by_id: HashMap<String, usize> = HashMap::new();
        for line in &lines {
            for op in ops_of(store, id, line)? {
                match op {
                    Op::Accept { id, text } => {
                        if !by_id.contains_key(&id) {
                            by_id.insert(id.clone(), messages.len());
                            messages.push(SimMessage {
                                id,
                                role: "user",
                                at: line.at.clone(),
                                text,
                                indexed: false,
                                gone: false,
                            });
                        }
                    }
                    Op::Edit { id, text } => {
                        if let Some(&i) = by_id.get(&id)
                            && !messages[i].indexed
                        {
                            messages[i].text = text;
                        }
                    }
                    Op::Cancel { id } => {
                        if let Some(&i) = by_id.get(&id)
                            && !messages[i].indexed
                        {
                            messages[i].gone = true;
                            by_id.remove(&id);
                        }
                    }
                    Op::Deliver { id } => {
                        if let Some(&i) = by_id.get(&id) {
                            messages[i].indexed = true;
                        }
                    }
                    Op::Finished { id, role, text } => {
                        if let Some(i) = by_id.remove(&id) {
                            messages[i].gone = true;
                        }
                        by_id.insert(id.clone(), messages.len());
                        messages.push(SimMessage {
                            id,
                            role,
                            at: line.at.clone(),
                            text,
                            indexed: true,
                            gone: false,
                        });
                    }
                }
            }
        }
        let mut conn = lock(&self.write);
        let tx = conn.transaction()?;
        if store.last_seq(id).is_none() {
            delete_thread_rows(&tx, id.as_str())?;
            tx.commit()?;
            return Ok(());
        }
        let mut row = read_row(&tx, id.as_str())?;
        if row.as_ref().is_some_and(|r| r.epoch != card.epoch.as_str()) {
            delete_thread_rows(&tx, id.as_str())?;
            row = None;
        }
        // Rows an append wrote since are newer than this read: keep them.
        let present: HashSet<String> = {
            let mut stmt = tx.prepare("SELECT message_id FROM messages WHERE thread_id = ?1")?;
            stmt.query_map([id.as_str()], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        let add: Vec<&SimMessage> = messages
            .iter()
            .filter(|m| !m.gone && !present.contains(&m.id))
            .collect();
        let floor: i64 = tx.query_row("SELECT coalesce(min(rowid), 1) FROM messages", [], |r| {
            r.get(0)
        })?;
        let first_rowid = floor - add.len() as i64;
        for (rowid, m) in (first_rowid..).zip(add) {
            tx.execute(
                "INSERT INTO messages (rowid, thread_id, message_id, role, created_at, text,
                   indexed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![rowid, id.as_str(), m.id, m.role, m.at, m.text, m.indexed],
            )?;
            if m.indexed {
                tx.execute(
                    "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                    params![rowid, m.text],
                )?;
            }
        }
        let (indexed_seq, missing_to, meta_seq) = match &row {
            Some(r) => (
                r.indexed_seq.max(last),
                if r.missing_to <= last {
                    0
                } else {
                    r.missing_to
                },
                Some(r.meta_seq),
            ),
            None => (last, 0, None),
        };
        write_row(&tx, card, indexed_seq, missing_to, meta_seq)?;
        tx.commit()?;
        Ok(())
    }

    /// Start the background backfill once (after the first cards frame). It holds the store
    /// weakly, so it never keeps the store lock past the host, and ends with the host.
    pub fn start_backfill(
        self: &Arc<Self>,
        store: Weak<dyn ThreadStore>,
        pressure: Arc<dyn Pressure>,
    ) {
        {
            let mut state = lock(&self.backfill);
            if state.started || self.is_complete() {
                return;
            }
            state.started = true;
        }
        let index = self.clone();
        let spawned = std::thread::Builder::new()
            .name("search-backfill".into())
            .spawn(move || {
                lower_thread_priority();
                let started = std::time::Instant::now();
                loop {
                    let Some(store) = store.upgrade() else { return };
                    let step = index.backfill_step(&*store, &*pressure, BATCH);
                    drop(store);
                    match step {
                        Ok(Step::Done) => {
                            tracing::info!(
                                progress = ?lock(&index.backfill).progress,
                                secs = started.elapsed().as_secs(),
                                "search index backfill done"
                            );
                            return;
                        }
                        Ok(Step::More) => std::thread::sleep(BATCH_GAP),
                        Ok(Step::Paused) => std::thread::sleep(PAUSE_RECHECK),
                        Err(why) => {
                            tracing::warn!(%why, "search index backfill error");
                            std::thread::sleep(ERROR_BACKOFF);
                        }
                    }
                }
            });
        if let Err(why) = spawned {
            tracing::warn!(%why, "search index backfill not started");
        }
    }
}

/// The OS's background priority for this thread (macOS: CPU and I/O background band; Linux:
/// nice 19 for this thread). Best effort.
fn lower_thread_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: plain syscall on the calling thread.
    unsafe {
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscall on the calling thread (its tid).
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 19);
    }
}
