//! Background backfill of an incomplete index (owner decision 2026-11-29): a new, emptied or
//! unreadable `search.sqlite` next to existing threads.
//!
//! - It starts only once the first cards frame was written to a client's socket
//!   ([crate::api::WsHost::cards_caught_up]), so the start-up budget is untouched; nothing reads a
//!   thread body before.
//! - Most recently updated threads first: those are what people search for.
//! - Low priority: a background thread at the OS's lowest priority, a few threads per batch with a
//!   pause between, and a pause while host pressure is not ok ([Pressure]). Each thread's body is
//!   read once, outside the index lock; only lines appended after that read are read again,
//!   under the lock, so nothing an append wrote meanwhile is lost.
//! - Appends keep indexing meanwhile.
//! - Searches answer `index_complete: false` with [Progress] until it ends. A thread that fails
//!   to read is retried once; if it still fails the index stays incomplete (the next start
//!   tries again), so results never claim completeness over a missing thread.
//! - Resumable: a done thread has a `threads` row with nothing missing, so a restart rebuilds the
//!   queue from the threads still lacking.
//! - It holds the store weakly and only for one thread at a time; host shutdown stops and joins it
//!   ([SearchIndex::stop_backfill]), so it never keeps the store lock past the host.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use goat2_contracts::{LogLine, ThreadCard, ThreadId};
use rusqlite::params;

use super::documents::queue::{Carried, enqueue_all, remove_of_thread};
use super::documents::source::{DocumentRef, named};
use super::{
    Delivered, Op, Prepared, Progress, SearchError, SearchIndex, SearchResult, alloc_rowid,
    alloc_rowids_below, delete_thread_rows, is_message_text, lock, parse_us, prepare, read_row,
    rowid_base, store_err, write_row,
};
use crate::store::ThreadStore;

/// Threads per batch.
pub const BATCH: usize = 8;
/// Rows whose second copy of pair terms one transaction clears.
const PAIR_TEXT_BATCH: usize = 256;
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
    /// Some threads could not be read, also on a retry: the index stays incomplete until the
    /// next start tries again.
    Stalled,
}

#[derive(Debug, Default)]
pub struct State {
    started: bool,
    queue: Option<VecDeque<ThreadId>>,
    failed: Vec<ThreadId>,
    retried: bool,
    /// [SearchIndex] generation the queue was built in.
    generation: u64,
    pub(super) progress: Progress,
}

/// A message as the whole log leaves it.
pub(super) struct SimMessage {
    id: String,
    /// An assistant message's run; empty for a person's message.
    run: String,
    role: &'static str,
    at: String,
    text: String,
    indexed: bool,
    gone: bool,
}

/// The messages a thread's log leaves, in log order, and the files they carry (the same ops as live
/// indexing).
pub(super) fn simulate(items: &[Prepared]) -> (Vec<SimMessage>, Vec<Carried>) {
    let mut messages: Vec<SimMessage> = Vec::new();
    let mut carried: Vec<Carried> = Vec::new();
    // Keyed like the index rows: a person's messages by input id, answers by (id, run).
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for item in items {
        for op in &item.ops {
            match op {
                Op::Accept { id, text, attached } => {
                    if !by_id.contains_key(id) {
                        carry(&mut carried, id, "", "user", &item.at, attached, false);
                        by_id.insert(id.clone(), messages.len());
                        messages.push(SimMessage {
                            id: id.clone(),
                            run: String::new(),
                            role: "user",
                            at: item.at.clone(),
                            text: text.clone(),
                            indexed: false,
                            gone: false,
                        });
                    }
                }
                Op::Edit { id, text } => {
                    if let Some(&i) = by_id.get(id)
                        && !messages[i].indexed
                    {
                        messages[i].text = text.clone();
                    }
                }
                Op::Cancel { id } => {
                    if let Some(&i) = by_id.get(id)
                        && !messages[i].indexed
                    {
                        messages[i].gone = true;
                        by_id.remove(id);
                        carried.retain(|c| c.delivered || c.message != *id || !c.run.is_empty());
                    }
                }
                Op::Deliver { id, text } => match by_id.get(id) {
                    Some(&i) if !messages[i].indexed => {
                        let named = named(&messages[i].text);
                        carry(&mut carried, id, "", "user", &messages[i].at, &named, true);
                        if is_message_text(&messages[i].text) {
                            messages[i].indexed = true;
                        } else {
                            messages[i].gone = true;
                            by_id.remove(id);
                        }
                    }
                    Some(_) => {}
                    None => {
                        if let Some(text) = text.as_ref().filter(|t| is_message_text(t)) {
                            carry(&mut carried, id, "", "user", &item.at, &named(text), true);
                            by_id.insert(id.clone(), messages.len());
                            messages.push(SimMessage {
                                id: id.clone(),
                                run: String::new(),
                                role: "user",
                                at: item.at.clone(),
                                text: text.clone(),
                                indexed: true,
                                gone: false,
                            });
                        }
                    }
                },
                Op::Finished {
                    id,
                    run,
                    role,
                    text,
                    attached,
                } => {
                    if *role != "user" {
                        carried.retain(|c| c.message != *id || c.run != *run);
                    }
                    let mut documents = attached.clone();
                    documents.extend(named(text));
                    carry(&mut carried, id, run, role, &item.at, &documents, true);
                    let key = if run.is_empty() {
                        id.clone()
                    } else {
                        format!("{id}\u{0}{run}")
                    };
                    if let Some(i) = by_id.remove(&key) {
                        messages[i].gone = true;
                    }
                    by_id.insert(key, messages.len());
                    messages.push(SimMessage {
                        id: id.clone(),
                        run: run.clone(),
                        role,
                        at: item.at.clone(),
                        text: text.clone(),
                        indexed: true,
                        gone: !is_message_text(text),
                    });
                }
            }
        }
    }
    messages.retain(|m| !m.gone);
    (messages, carried)
}

/// Adds the files of one message; `delivered` also holds for the ones it carried before.
fn carry(
    carried: &mut Vec<Carried>,
    message: &str,
    run: &str,
    role: &'static str,
    at: &str,
    documents: &[DocumentRef],
    delivered: bool,
) {
    if delivered {
        for c in carried
            .iter_mut()
            .filter(|c| c.message == message && c.run == run)
        {
            c.delivered = true;
        }
    }
    if !documents.is_empty() {
        carried.push(Carried {
            message: message.to_owned(),
            run: run.to_owned(),
            role,
            at: at.to_owned(),
            documents: documents.to_vec(),
            delivered,
        });
    }
}

/// How many times a backfill commit reads the lines appended meanwhile before it gives up on the
/// thread for this pass (it is retried).
const COMMIT_ATTEMPTS: usize = 4;

impl SearchIndex {
    /// Backfill progress while the index is incomplete.
    pub fn progress(&self) -> Option<Progress> {
        self.status().1
    }

    /// Completeness and progress read together (progress is set exactly when incomplete).
    pub fn status(&self) -> (bool, Option<Progress>) {
        let state = lock(&self.backfill);
        let complete = self.is_complete() && self.pairs_complete();
        (complete, (!complete).then_some(state.progress))
    }

    pub fn set_progress(&self, progress: Progress) {
        lock(&self.backfill).progress = progress;
    }

    /// The backfill's counts, whatever the completeness flag says.
    pub fn backfill_progress(&self) -> Progress {
        lock(&self.backfill).progress
    }

    pub fn reset_backfill(&self) {
        let mut state = lock(&self.backfill);
        state.queue = None;
        state.failed.clear();
        state.retried = false;
    }

    /// Index up to `batch` threads the index lacks, newest first, stopping as soon as host
    /// pressure is not ok. One consumer at a time (the background worker, a rebuild).
    pub fn backfill_step(
        &self,
        store: &dyn ThreadStore,
        pressure: &dyn Pressure,
        batch: usize,
    ) -> SearchResult<Step> {
        let _pass = lock(&self.pass);
        self.backfill_step_locked(store, pressure, batch)
    }

    /// [SearchIndex::backfill_step] for the background worker: a pass held by an on-demand
    /// rebuild makes it pause (and see the stop flag), never wait for the whole rebuild.
    fn backfill_step_try(
        &self,
        store: &dyn ThreadStore,
        pressure: &dyn Pressure,
        batch: usize,
    ) -> SearchResult<Step> {
        let _pass = match self.pass.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Ok(Step::Paused),
        };
        self.backfill_step_locked(store, pressure, batch)
    }

    /// [SearchIndex::backfill_step] for a caller that holds the pass lock.
    pub fn backfill_step_locked(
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
            let indexed = match store.card_checked(&id) {
                // Deleted since the queue was built: nothing to index.
                Ok(None) => true,
                // Unreadable (a failed first-touch read): not indexed, retried.
                Err(why) => {
                    tracing::warn!(thread = %id, %why, "search backfill could not read a thread");
                    false
                }
                Ok(Some(card)) => match self.backfill_thread(store, &card) {
                    Ok(()) => true,
                    Err(why) => {
                        tracing::warn!(thread = %id, %why, "search backfill could not index a thread");
                        false
                    }
                },
            };
            let mut state = lock(&self.backfill);
            if indexed {
                state.progress.indexed = (state.progress.indexed + 1).min(state.progress.total);
            } else {
                state.failed.push(id);
            }
            done += 1;
        }
        let mut state = lock(&self.backfill);
        if state.queue.as_ref().is_some_and(|q| !q.is_empty()) {
            return Ok(Step::More);
        }
        if state.failed.is_empty() {
            let generation = state.generation;
            drop(state);
            let conn = lock(&self.write);
            // A rebuild that emptied the index after this pass began starts its own pass.
            if self.generation.load(Ordering::SeqCst) != generation {
                return Ok(Step::More);
            }
            self.mark_complete(&conn, true)?;
            return Ok(Step::Done);
        }
        if !state.retried {
            state.retried = true;
            let failed = std::mem::take(&mut state.failed);
            state.queue = Some(failed.into());
            return Ok(Step::More);
        }
        Ok(Step::Stalled)
    }

    /// The threads still lacking, most recently updated first (to the microsecond, then card
    /// seq, as search orders them).
    fn ensure_queue(&self, store: &dyn ThreadStore) -> SearchResult<()> {
        if lock(&self.backfill).queue.is_some() {
            return Ok(());
        }
        let mut cards = store.cards();
        cards.sort_by(|a, b| {
            parse_us(&b.updated_at)
                .cmp(&parse_us(&a.updated_at))
                .then_with(|| b.card_seq.cmp(&a.card_seq))
                .then_with(|| b.id.as_str().cmp(a.id.as_str()))
        });
        let (rows, generation): (HashMap<String, (String, i64, i64)>, u64) = {
            let conn = lock(&self.write);
            let mut stmt = conn.prepare(
                "SELECT thread_id, epoch, missing_to, min(indexed_seq, meta_seq) FROM threads",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
                .collect::<Result<_, _>>()?;
            (rows, self.generation.load(Ordering::SeqCst))
        };
        let total = cards.len();
        let queue: VecDeque<ThreadId> = cards
            .into_iter()
            .filter(|card| {
                // Lacking, from another epoch, or behind its card (the start-up catch-up of an
                // incomplete index leaves those to this pass).
                rows.get(card.id.as_str())
                    .is_none_or(|(epoch, missing, seq)| {
                        *missing > 0
                            || epoch != card.epoch.as_str()
                            || (*seq as u64) < card.applied_seq
                    })
            })
            .map(|card| card.id)
            .collect();
        let mut state = lock(&self.backfill);
        state.progress = Progress {
            indexed: total - queue.len(),
            total,
        };
        state.queue = Some(queue);
        state.failed.clear();
        state.retried = false;
        state.generation = generation;
        Ok(())
    }

    /// Read one thread once (outside the index lock) and make its rows what its log says.
    pub fn backfill_thread(&self, store: &dyn ThreadStore, card: &ThreadCard) -> SearchResult<()> {
        // The head before the read: the read covers at least that far, skipped lines included.
        let head = store.last_seq(&card.id).unwrap_or(0);
        let lines = store.read_after(&card.id, 0).map_err(store_err)?;
        self.backfill_commit(store, card, lines, head)
    }

    /// The second half of [SearchIndex::backfill_thread], given the lines read before the lock.
    /// The replay (blob reads, text normalisation) is prepared without the index lock, which
    /// every append shares; under it only the rows are written. Lines an append wrote since the
    /// read (indexed live against rows this replaces) are read after releasing the lock, and the
    /// commit is tried again, so the whole log decides.
    pub fn backfill_commit(
        &self,
        store: &dyn ThreadStore,
        card: &ThreadCard,
        lines: Vec<LogLine>,
        head_before_read: u64,
    ) -> SearchResult<()> {
        let id = &card.id;
        let mut items = prepare(store, id, &lines, &Delivered::new())?;
        let (mut messages, mut carried) = simulate(&items);
        // The read covered every line up to here, skipped ones (event types this build does not
        // know) included: at least the head the store had before the read.
        let mut covered = items.last().map_or(0, |i| i.seq).max(head_before_read);
        for _ in 0..COMMIT_ATTEMPTS {
            let read_to = covered;
            let mut conn = lock(&self.write);
            let tx = conn.transaction()?;
            // The card columns are written from the live card (same epoch, the newest): the
            // read below can reach past the card the queue took.
            let live = match store.card_checked(id).map_err(store_err)? {
                None => {
                    delete_thread_rows(&tx, id.as_str())?;
                    tx.commit()?;
                    return Ok(());
                }
                // Made again under the same id since the queue read its card: the next pass has it.
                Some(live) if live.epoch != card.epoch => return Ok(()),
                Some(live) => live,
            };
            let row = read_row(&tx, id.as_str())?.filter(|r| r.epoch == card.epoch.as_str());
            if let Some(r) = &row
                && r.indexed_seq > read_to
            {
                drop(tx);
                drop(conn);
                let head = store.last_seq(id).unwrap_or(0);
                let tail = store.read_after(id, read_to).map_err(store_err)?;
                items.extend(prepare(store, id, &tail, &Delivered::new())?);
                (messages, carried) = simulate(&items);
                // That read covered at least the head the store had before it.
                covered = items
                    .last()
                    .map_or(covered, |i| i.seq)
                    .max(covered)
                    .max(head);
                continue;
            }
            tx.execute(
                "DELETE FROM message_search WHERE rowid IN
                   (SELECT rowid FROM messages WHERE thread_id = ?1 AND indexed = 1)",
                [id.as_str()],
            )?;
            tx.execute("DELETE FROM messages WHERE thread_id = ?1", [id.as_str()])?;
            remove_of_thread(&tx, id.as_str())?;
            enqueue_all(&tx, id.as_str(), &carried)?;
            // One block per microsecond below the threads written before (newer ones).
            let mut per_us: HashMap<i64, i64> = HashMap::new();
            let bases: Vec<i64> = messages.iter().map(|m| rowid_base(&m.at)).collect();
            for base in &bases {
                *per_us.entry(*base).or_default() += 1;
            }
            let mut next: HashMap<i64, Option<i64>> = HashMap::new();
            for (m, base) in messages.iter().zip(bases) {
                let slot = match next.get(&base) {
                    Some(slot) => *slot,
                    None => alloc_rowids_below(&tx, base, per_us[&base])?,
                };
                next.insert(base, slot.map(|s| s + 1));
                let rowid = match slot {
                    Some(rowid) => rowid,
                    None => alloc_rowid(&tx, &m.at)?,
                };
                let bigrams = if m.indexed {
                    super::index_pairs(&tx, rowid, &m.text)?
                } else {
                    None
                };
                tx.execute(
                    "INSERT INTO messages (rowid, thread_id, message_id, role, created_at, text,
                       indexed, run_id, cjk_bigrams) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        rowid,
                        id.as_str(),
                        m.id,
                        m.role,
                        m.at,
                        m.text,
                        m.indexed,
                        m.run,
                        bigrams,
                    ],
                )?;
                if m.indexed {
                    tx.execute(
                        "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
                        params![rowid, m.text],
                    )?;
                }
            }
            let indexed_seq = row.as_ref().map_or(read_to, |r| r.indexed_seq.max(read_to));
            write_row(&tx, &live, indexed_seq, 0, row.map(|r| r.meta_seq))?;
            tx.commit()?;
            self.documents.wake_for(&conn);
            self.maybe_maintain_locked(&conn);
            return Ok(());
        }
        Err(SearchError::Store(format!(
            "thread {id} kept changing while it was backfilled"
        )))
    }

    /// Start the background backfill once (after the first cards frame went out).
    pub fn start_backfill(
        self: &Arc<Self>,
        store: Weak<dyn ThreadStore>,
        pressure: Arc<dyn Pressure>,
    ) {
        // The worker slot is held from the stop check through registering the thread, and
        // [SearchIndex::stop_backfill] takes it after setting the stop flag: a shutdown either
        // stops this start or finds the thread to join.
        let mut worker = lock(&self.worker);
        {
            let mut state = lock(&self.backfill);
            if state.started
                || (self.is_complete()
                    && self.pairs_complete()
                    && !self.pair_text_pending()
                    && !self.needs_auto_vacuum_migration())
                || self.stop.load(Ordering::SeqCst)
            {
                return;
            }
            state.started = true;
        }
        let index = self.clone();
        let spawned = std::thread::Builder::new()
            .name("search-backfill".into())
            .spawn(move || index.run_backfill(store, pressure));
        match spawned {
            Ok(handle) => *worker = Some(handle),
            Err(why) => tracing::warn!(%why, "search index backfill not started"),
        }
    }

    fn run_backfill(&self, store: Weak<dyn ThreadStore>, pressure: Arc<dyn Pressure>) {
        lower_thread_priority();
        if self.is_complete() && self.pairs_complete() {
            self.finish_backfill(&*pressure);
            return;
        }
        let started = std::time::Instant::now();
        loop {
            let mut step = Step::More;
            // One thread per store hold: the store lives no longer than one thread's read.
            for _ in 0..BATCH {
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                let Some(strong) = store.upgrade() else {
                    return;
                };
                let result = if !self.pairs_complete() {
                    if !pressure.ok() {
                        Ok(Step::Paused)
                    } else {
                        self.migrate_pairs_batch(256).map(|done| {
                            if done && self.is_complete() {
                                Step::Done
                            } else {
                                Step::More
                            }
                        })
                    }
                } else {
                    self.backfill_step_try(&*strong, &*pressure, 1).map(|step| {
                        if step == Step::Done && !self.pairs_complete() {
                            Step::More
                        } else {
                            step
                        }
                    })
                };
                drop(strong);
                step = match result {
                    Ok(step) => step,
                    Err(why) => {
                        tracing::warn!(%why, "search index backfill error");
                        self.heal_after(&why);
                        self.pause(ERROR_BACKOFF);
                        Step::More
                    }
                };
                if step != Step::More {
                    break;
                }
            }
            match step {
                Step::Done | Step::Stalled => {
                    self.finish_backfill(&*pressure);
                    tracing::info!(
                        ?step,
                        progress = ?lock(&self.backfill).progress,
                        secs = started.elapsed().as_secs(),
                        "search index backfill ended"
                    );
                    return;
                }
                Step::More => self.pause(BATCH_GAP),
                Step::Paused => self.pause(PAUSE_RECHECK),
            }
        }
    }

    /// What follows a finished backfill: the auto-vacuum migration, then the second copies of pair
    /// terms an earlier build left, whose pages go back to the file system.
    fn finish_backfill(&self, pressure: &dyn Pressure) {
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Err(why) = self.heal(super::heal::START_CHECK) {
            tracing::warn!(%why, "search index: text index not checked; the next start tries again");
        }
        self.migrate_auto_vacuum_if_needed();
        if self.pairs_complete()
            && self.pair_text_pending()
            && let Err(why) = self.clear_pair_text(pressure)
        {
            tracing::warn!(%why, "search index pair text not cleared; the next start tries again");
        }
        self.maintain(true);
    }

    /// Clears every second copy, a small batch at a time, waiting while the host is under pressure.
    /// Stopping midway loses nothing: the next start finds the rows that are left.
    fn clear_pair_text(&self, pressure: &dyn Pressure) -> SearchResult<()> {
        let mut cursor = i64::MIN;
        let mut cleared = false;
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            if !pressure.ok() {
                self.pause(PAUSE_RECHECK);
                continue;
            }
            let Some(last) = self.clear_pair_text_batch(cursor, PAIR_TEXT_BATCH)? else {
                break;
            };
            cursor = last;
            cleared = true;
            self.pause(BATCH_GAP);
        }
        self.pair_text_pending.store(false, Ordering::SeqCst);
        while cleared && !self.stop.load(Ordering::SeqCst) && self.vacuum_step()? {
            self.pause(BATCH_GAP);
        }
        Ok(())
    }

    /// Wait up to `time`, or until [SearchIndex::stop_backfill].
    fn pause(&self, time: Duration) {
        let (mutex, condvar) = &self.wake;
        let guard = lock(mutex);
        if !self.stop.load(Ordering::SeqCst) {
            let _ = condvar.wait_timeout(guard, time);
        }
    }

    /// Stop the backfill and wait for it (host shutdown): at most the thread it is reading.
    pub fn stop_backfill(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.stop_documents();
        {
            let _guard = lock(&self.wake.0);
            self.wake.1.notify_all();
        }
        let handle = lock(&self.worker).take();
        if let Some(handle) = handle
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
        self.maintain(true);
    }
}

/// The OS's background priority for this thread (macOS: CPU and I/O background band; Linux:
/// nice 19 for this thread). Best effort.
pub(super) fn lower_thread_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: plain syscall on the calling thread.
    unsafe {
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscalls on the calling thread (its tid). The tid comes from the raw gettid syscall:
    // glibc's gettid() wrapper exists only from 2.30, and the Linux release links at the glibc 2.28 floor
    // (goat2-release.yml zigbuild), where a libc::gettid() call is an undefined symbol (release run 47367001889).
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid);
        libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, 19);
    }
}
