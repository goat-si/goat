//! [SearchingStore]: the thread store with search indexing on every write, and the host's search
//! entry points.

use std::collections::{HashMap, VecDeque};
#[cfg(test)]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use goat2_contracts::{LogEvent, LogLine, ThreadCard, ThreadCreated, ThreadId};

use super::{
    Delivered, SearchError, SearchIndex, SearchRequest, SearchResult, SearchResults,
    delivered_texts, lock,
};
use crate::store::{Appended, CardsAfter, StoreResult, ThreadStore};

/// Index writes waiting for the indexer. A full queue never makes a store write wait: the
/// indexer reads that thread's missed lines from its log instead.
pub(super) const INDEX_QUEUE_CAPACITY: usize = 128;
/// The pauses before each retry of a thread whose index write failed. After the last one the
/// thread is left behind; the next start's catch-up reads it (as the backfill gives up after one
/// retry).
#[cfg(not(test))]
pub(super) const INDEX_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(10),
    Duration::from_secs(60),
];
#[cfg(test)]
pub(super) const INDEX_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
];
/// Quiet window before running one incremental FTS5 merge step while `merge_pending` is set.
/// Once all pending merges clear (and no retries are due), the indexer parks on its condvar
/// indefinitely with zero idle wakeups until new work, an external merge trigger, or shutdown.
const IDLE_MERGE_DELAY: Duration = Duration::from_millis(200);

/// One write for the indexer thread.
struct IndexJob {
    /// The write's handoff ticket ([SearchIndex::wait_indexed]).
    ticket: u64,
    id: ThreadId,
    /// The seq after which this write's lines start: where a retry reads from.
    after: u64,
    work: Work,
}

enum Work {
    /// Lines a write put in the log, with the waiting inputs' texts read before it.
    Written {
        card: Box<ThreadCard>,
        lines: Vec<LogLine>,
        delivered: Delivered,
    },
    /// A purge rewrote the thread's log: its rows are replaced.
    Rewritten(ThreadId, mpsc::Sender<SearchResult<bool>>),
    /// Clear what deleted rows left in the index file.
    Scrub(mpsc::Sender<SearchResult<bool>>),
    /// The thread was deleted: its rows go unless it was made again since.
    Deleted,
}

/// Writes of one thread that did not fit in the queue: its lines after `after` are read from
/// the log.
struct Missed {
    after: u64,
    tickets: Vec<u64>,
}

/// Queue and lifecycle state shared under one mutex + condvar so writes, overflowed `missed`
/// writes, external merge wakeups, and shutdown never race or need a fixed polling tick.
#[derive(Default)]
struct QueueState {
    jobs: VecDeque<IndexJob>,
    missed: HashMap<ThreadId, Missed>,
    /// Set when the store is dropped: the indexer stops without finishing queued work.
    stop: bool,
    /// Set when the indexer thread exits (stop or panic): new writes mark tickets done at once.
    closed: bool,
    /// Bumped whenever an external `schedule_merges()` call wants a parked indexer to wake.
    merge_epoch: u64,
}

/// Event-driven queue shared between [`SearchingStore`] and its `search-indexer` thread.
pub(super) struct IndexerQueue {
    state: Mutex<QueueState>,
    wake: Condvar,
    /// A write found the indexer gone (logged once).
    gone_reported: AtomicBool,
    #[cfg(test)]
    idle_wakeups: AtomicU64,
}

impl Default for IndexerQueue {
    fn default() -> Self {
        Self {
            state: Mutex::new(QueueState::default()),
            wake: Condvar::new(),
            gone_reported: AtomicBool::new(false),
            #[cfg(test)]
            idle_wakeups: AtomicU64::new(0),
        }
    }
}

impl IndexerQueue {
    pub(super) fn wake_for_merge(&self) {
        let mut state = lock(&self.state);
        state.merge_epoch = state.merge_epoch.wrapping_add(1);
        drop(state);
        self.wake.notify_one();
    }

    fn is_stopped(&self) -> bool {
        lock(&self.state).stop
    }
}

/// The thread store with search indexing on every write (see the module docs). Reads pass
/// through unchanged. A write hands its lines to the indexer thread and returns: it never waits
/// for the index lock, which searches' maintenance, a rebuild and the backfill also take.
pub struct SearchingStore {
    inner: Arc<dyn ThreadStore>,
    index: Arc<SearchIndex>,
    queue: Option<Arc<IndexerQueue>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Reads the documents messages carry; none when this process has no document worker.
    documents: Option<std::thread::JoinHandle<()>>,
}

impl SearchingStore {
    pub fn new(inner: Arc<dyn ThreadStore>, index: Arc<SearchIndex>) -> Self {
        let queue = Arc::new(IndexerQueue::default());
        index.handoff_open();
        index.set_indexer_wake(Arc::downgrade(&queue));
        let worker = {
            let store = inner.clone();
            let index = index.clone();
            let queue = queue.clone();
            std::thread::Builder::new()
                .name("search-indexer".into())
                .spawn(move || run_indexer(&queue, &*store, &index))
        };
        let worker = match worker {
            Ok(worker) => Some(worker),
            Err(why) => {
                // Writes still succeed; the next start's catch-up indexes what they wrote.
                tracing::error!(%why, "search indexer did not start");
                lock(&queue.state).closed = true;
                index.handoff_close();
                None
            }
        };
        let documents = index.start_documents(inner.clone());
        Self {
            inner,
            index,
            queue: worker.as_ref().map(|_| queue),
            worker,
            documents,
        }
    }

    #[cfg(test)]
    pub(crate) fn indexer_idle_wakeups_for_test(&self) -> u64 {
        self.queue
            .as_ref()
            .map_or(0, |q| q.idle_wakeups.load(Ordering::Relaxed))
    }

    pub fn index(&self) -> &Arc<SearchIndex> {
        &self.index
    }

    pub fn inner(&self) -> &Arc<dyn ThreadStore> {
        &self.inner
    }

    fn queue(&self, id: &ThreadId, after: u64, work: Work) {
        let Some(queue) = &self.queue else {
            return;
        };
        // The ticket comes first: a search that starts after this write returns waits for it.
        let ticket = self.index.handoff_ticket();
        let job = IndexJob {
            ticket,
            id: id.clone(),
            after,
            work,
        };
        let mut state = lock(&queue.state);
        if state.closed || state.stop {
            drop(state);
            // The log stays the source: the next start's catch-up indexes this write.
            if !queue.gone_reported.swap(true, Ordering::SeqCst) {
                tracing::error!("search indexer stopped; writes are indexed at the next start");
            }
            self.index.handoff_done([ticket]);
            return;
        }
        if state.jobs.len() < INDEX_QUEUE_CAPACITY {
            state.jobs.push_back(job);
        } else {
            let entry = state.missed.entry(job.id).or_insert(Missed {
                after: job.after,
                tickets: Vec::new(),
            });
            entry.after = entry.after.min(job.after);
            entry.tickets.push(ticket);
        }
        drop(state);
        queue.wake.notify_one();
    }

    /// The waiting inputs' texts before an append that may deliver some (read from the fold the
    /// store keeps in memory), so a delivery whose `input.accepted` the index lacks still
    /// becomes searchable in that append.
    fn delivered(&self, id: &ThreadId, events: Option<&[LogEvent]>) -> Delivered {
        let delivers = events.is_none_or(|events| {
            events
                .iter()
                .any(|e| matches!(e, LogEvent::RunStarted(_) | LogEvent::InputDelivered(_)))
        });
        if !delivers {
            return Delivered::new();
        }
        self.inner
            .fold(id)
            .map(|fold| delivered_texts(&fold))
            .unwrap_or_default()
    }

    fn indexed(
        &self,
        id: &ThreadId,
        delivered: &Delivered,
        appended: StoreResult<Appended>,
    ) -> StoreResult<Appended> {
        if let Ok(appended) = &appended {
            self.queue_written(id, appended.card.clone(), appended.lines.clone(), delivered);
        }
        appended
    }

    fn indexed_opt(
        &self,
        id: &ThreadId,
        delivered: &Delivered,
        appended: StoreResult<Option<Appended>>,
    ) -> StoreResult<Option<Appended>> {
        if let Ok(Some(appended)) = &appended {
            self.queue_written(id, appended.card.clone(), appended.lines.clone(), delivered);
        }
        appended
    }

    fn queue_written(
        &self,
        id: &ThreadId,
        card: ThreadCard,
        lines: Vec<LogLine>,
        delivered: &Delivered,
    ) {
        let after = lines.first().map_or(0, |line| line.seq.saturating_sub(1));
        self.queue(
            id,
            after,
            Work::Written {
                card: Box::new(card),
                lines,
                delivered: delivered.clone(),
            },
        );
    }

    /// Have the indexer do `work` after every write queued before it, and wait for the answer. A
    /// queued write still holds lines a purge has replaced, so the index must not change earlier.
    /// Without an indexer nothing is queued and `direct` runs here.
    fn after_queued_writes(
        &self,
        work: impl FnOnce(mpsc::Sender<SearchResult<bool>>) -> Work,
        direct: impl Fn() -> SearchResult<bool>,
    ) -> StoreResult<bool> {
        let failed = |why: String| {
            crate::store::StoreError::Io(std::io::Error::other(format!("search index: {why}")))
        };
        if let Some(queue) = &self.queue {
            let (reply, answer) = mpsc::channel();
            let ticket = self.index.handoff_ticket();
            let job = IndexJob {
                ticket,
                id: ThreadId::new(""),
                after: 0,
                work: work(reply),
            };
            let queued = {
                let mut state = lock(&queue.state);
                if state.closed || state.stop {
                    false
                } else {
                    // Synchronous barrier job: always queued in order behind earlier writes.
                    state.jobs.push_back(job);
                    true
                }
            };
            if queued {
                queue.wake.notify_one();
                if let Ok(result) = answer.recv() {
                    return result.map_err(|why| failed(why.to_string()));
                }
            } else {
                self.index.handoff_done([ticket]);
            }
        }
        direct().map_err(|why| failed(why.to_string()))
    }
}

impl Drop for SearchingStore {
    /// Stops the indexer: the write it is applying finishes, queued and missed writes and pending
    /// retries are left to the next start's catch-up, so the store is released with the host.
    fn drop(&mut self) {
        if let Some(queue) = self.queue.take() {
            {
                let mut state = lock(&queue.state);
                state.stop = true;
            }
            queue.wake.notify_all();
        }
        self.index.stop_documents();
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("search indexer panicked");
        }
        if let Some(documents) = self.documents.take()
            && documents.join().is_err()
        {
            tracing::error!("document search panicked");
        }
    }
}

/// Closes the handoff and clears queued jobs when the indexer ends for any reason (a stop or a
/// panic): searches stop waiting for writes nothing will index live, and any blocked
/// `after_queued_writes` caller wakes immediately when its reply sender drops.
struct CloseHandoff<'a> {
    index: &'a SearchIndex,
    queue: &'a IndexerQueue,
}

impl Drop for CloseHandoff<'_> {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.queue.state);
            state.closed = true;
            state.jobs.clear();
            state.missed.clear();
        }
        self.queue.wake.notify_all();
        self.index.handoff_close();
    }
}

/// A thread whose index write failed, retried after a pause.
struct Retry {
    after: u64,
    /// Retries already made.
    made: usize,
    due: Instant,
}

/// The indexer thread: applies queued writes in order, reads the lines of writes that did not
/// fit in the queue from their threads' logs, and retries a thread whose write failed a few
/// times. Parks indefinitely on its condvar when idle (zero wakeups/s) and ends when the store
/// is dropped.
fn run_indexer(queue: &IndexerQueue, store: &dyn ThreadStore, index: &SearchIndex) {
    let _close = CloseHandoff { index, queue };
    let mut retries: HashMap<ThreadId, Retry> = HashMap::new();
    loop {
        // 1. Missed writes first: their tickets are older than anything queued after them.
        let missed = {
            let mut state = lock(&queue.state);
            if state.stop {
                return;
            }
            std::mem::take(&mut state.missed)
        };
        for (id, missed) in missed {
            if queue.is_stopped() {
                return;
            }
            let result = index.reconcile_thread(store, &id, missed.after);
            index.handoff_done(missed.tickets);
            settle(&mut retries, id, missed.after, result);
        }

        // 2. Due retries before new queued writes.
        let now = Instant::now();
        let due: Vec<ThreadId> = retries
            .iter()
            .filter(|(_, retry)| retry.due <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            if queue.is_stopped() {
                return;
            }
            let Some(retry) = retries.remove(&id) else {
                continue;
            };
            if let Err(why) = index.reconcile_thread(store, &id, retry.after) {
                let made = retry.made + 1;
                match INDEX_RETRY_DELAYS.get(made) {
                    Some(delay) => {
                        tracing::debug!(thread = %id, %why, made, "search index retry failed");
                        retries.insert(
                            id,
                            Retry {
                                after: retry.after,
                                made,
                                due: Instant::now() + *delay,
                            },
                        );
                    }
                    None => tracing::warn!(
                        thread = %id, %why,
                        "search index retries failed; the thread is indexed at the next start"
                    ),
                }
            }
        }

        // 3. Pop the next queued job, or sleep event-driven until work / retry / pending merge.
        let job = {
            let mut state = lock(&queue.state);
            if state.stop {
                return;
            }
            if !state.missed.is_empty() {
                continue;
            }
            if let Some(job) = state.jobs.pop_front() {
                job
            } else {
                let now = Instant::now();
                let retry_wait = retries
                    .values()
                    .map(|retry| retry.due.saturating_duration_since(now))
                    .min();
                if retry_wait == Some(Duration::ZERO) {
                    continue;
                }
                let seen_merge_epoch = state.merge_epoch;
                let merge_wait = index.has_merge_pending().then_some(IDLE_MERGE_DELAY);
                let wait = match (retry_wait, merge_wait) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let timed_out = match wait {
                    Some(dur) => {
                        let (guard, timeout_res) = queue
                            .wake
                            .wait_timeout_while(state, dur, |s| {
                                !s.stop
                                    && s.jobs.is_empty()
                                    && s.missed.is_empty()
                                    && s.merge_epoch == seen_merge_epoch
                            })
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        state = guard;
                        timeout_res.timed_out()
                    }
                    None => {
                        state = queue
                            .wake
                            .wait_while(state, |s| {
                                !s.stop
                                    && s.jobs.is_empty()
                                    && s.missed.is_empty()
                                    && s.merge_epoch == seen_merge_epoch
                                    && !index.has_merge_pending()
                            })
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        false
                    }
                };
                #[cfg(test)]
                queue.idle_wakeups.fetch_add(1, Ordering::Relaxed);
                if state.stop {
                    return;
                }
                if !state.missed.is_empty() {
                    continue;
                }
                if let Some(job) = state.jobs.pop_front() {
                    job
                } else {
                    drop(state);
                    if timed_out && index.has_merge_pending() {
                        index.merge_if_idle();
                    }
                    continue;
                }
            }
        };

        if queue.is_stopped() {
            return;
        }
        index.note_index_write();
        let result = match job.work {
            // The caller waits for these and reports or retries a failure itself.
            Work::Rewritten(id, reply) => {
                retries.remove(&id);
                let _ = reply.send(index.replace_thread(store, &id).map(|()| true));
                index.handoff_done([job.ticket]);
                continue;
            }
            Work::Scrub(reply) => {
                let _ = reply.send(index.scrub());
                index.handoff_done([job.ticket]);
                continue;
            }
            Work::Written {
                card,
                lines,
                delivered,
            } => index
                .apply(store, &job.id, &card, Some(&lines), &delivered)
                .map(|_| ()),
            Work::Deleted => index.remove_if_gone(store, &job.id).map(|_| ()),
        };
        index.handoff_done([job.ticket]);
        settle(&mut retries, job.id, job.after, result);
    }
}

/// After a live write or a missed one: a success brings the thread up to its log (a gap is read),
/// so a pending retry goes; a failure schedules the first retry unless one is pending.
fn settle(
    retries: &mut HashMap<ThreadId, Retry>,
    id: ThreadId,
    after: u64,
    result: SearchResult<()>,
) {
    match result {
        Ok(()) => {
            retries.remove(&id);
        }
        Err(why) => match retries.get_mut(&id) {
            Some(retry) => retry.after = retry.after.min(after),
            None => {
                tracing::warn!(thread = %id, %why, "search index write failed; retrying");
                retries.insert(
                    id,
                    Retry {
                        after,
                        made: 0,
                        due: Instant::now() + INDEX_RETRY_DELAYS[0],
                    },
                );
            }
        },
    }
}

impl ThreadStore for SearchingStore {
    fn recover_thread(&self, id: &ThreadId) -> StoreResult<crate::store::RecoveredThread> {
        let recovered = self.inner.recover_thread(id)?;
        if let Some(settled) = &recovered.settled {
            self.queue_written(
                id,
                settled.card.clone(),
                settled.lines.clone(),
                &Delivered::new(),
            );
        }
        Ok(recovered)
    }

    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<goat2_contracts::ThreadCursor> {
        self.inner.recovery_boundary(id)
    }

    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &goat2_contracts::ThreadCursor,
    ) -> StoreResult<(goat2_contracts::ThreadCursor, Vec<Vec<u8>>)> {
        self.inner.recovery_scan(id, lower)
    }

    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &goat2_contracts::ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        let delivered = self.delivered(id, Some(&events));
        self.indexed(
            id,
            &delivered,
            self.inner.append_recovery_checked(id, boundary, events),
        )
    }

    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &goat2_contracts::ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Do not read the fold inside build: the checked store holds its slot lock there.
        let delivered = self.delivered(id, None);
        let appended = self.inner.append_recovery_decided(id, boundary, build);
        self.indexed_opt(id, &delivered, appended)
    }

    fn index_epoch(&self) -> goat2_contracts::Epoch {
        self.inner.index_epoch()
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.indexed(id, &Delivered::new(), self.inner.create(id, created))
    }

    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        let card = self.inner.restore_from_staged_dir(id, staged_dir)?;
        if let Ok(lines) = self.inner.read_after(id, 0) {
            self.queue_written(id, card.clone(), lines, &Delivered::new());
        }
        Ok(card)
    }

    fn prepare_connector_purge(
        &self,
        id: &ThreadId,
        purge: &crate::store::ConnectorPurge,
    ) -> StoreResult<(Vec<String>, crate::store::Asked)> {
        self.inner.prepare_connector_purge(id, purge)
    }

    fn purge_connector_data(
        &self,
        id: &ThreadId,
        purge: &crate::store::ConnectorPurge,
        files: &[String],
    ) -> StoreResult<crate::store::ConnectorPurgeReport> {
        let report = self.inner.purge_connector_data(id, purge, files)?;
        self.after_queued_writes(
            |reply| Work::Rewritten(id.clone(), reply),
            || self.index.replace_thread(&*self.inner, id).map(|()| true),
        )?;
        Ok(report)
    }

    fn scrub_after_purge(&self) -> StoreResult<bool> {
        let cards = self.inner.scrub_after_purge()?;
        let index = self.after_queued_writes(Work::Scrub, || self.index.scrub())?;
        Ok(cards && index)
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let delivered = self.delivered(id, Some(&events));
        self.indexed(id, &delivered, self.inner.append(id, events))
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &goat2_contracts::ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let delivered = self.delivered(id, Some(&events));
        self.indexed_opt(id, &delivered, self.inner.append_if(id, expected, events))
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // The events are built under the thread's write lock: look at them there and take the
        // waiting inputs' texts only for a batch that delivers one (the fold is not changing
        // while the lock is held).
        let mut delivered = Delivered::new();
        let mut decide = |card: &ThreadCard| {
            let events = build(card);
            delivered = self.delivered(id, Some(&events));
            events
        };
        let appended = self.inner.append_decided(id, &mut decide);
        self.indexed_opt(id, &delivered, appended)
    }

    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }

    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.inner.card_checked(id)
    }

    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.inner.fold(id)
    }

    fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, goat2_contracts::Fold)> {
        self.inner.card_and_fold(id)
    }

    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::Fold>> {
        self.inner.fold_checked(id)
    }

    fn resend_blocked(&self, id: &ThreadId) -> bool {
        self.inner.resend_blocked(id)
    }

    fn cards(&self) -> Vec<ThreadCard> {
        self.inner.cards()
    }

    fn card_count(&self) -> usize {
        self.inner.card_count()
    }

    fn any_card(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> bool {
        self.inner.any_card(pred)
    }

    fn cards_where(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        self.inner.cards_where(pred)
    }

    fn local_open_asks_count(&self) -> u32 {
        self.inner.local_open_asks_count()
    }

    fn card_status_counts(&self) -> crate::store::CardStatusCounts {
        self.inner.card_status_counts()
    }

    fn stop_background_work(&self) -> bool {
        self.inner.stop_background_work()
    }

    fn cards_after(&self, after: Option<&goat2_contracts::CardCursor>) -> CardsAfter {
        self.inner.cards_after(after)
    }

    // Never the trait's fallback: that copies and sorts every card, and mark_read asks under the
    // host command lock.
    fn card_head(&self) -> u64 {
        self.inner.card_head()
    }

    fn subscribe_cards(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> (
        CardsAfter,
        std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(after)
    }

    fn rollups(&self) -> Option<crate::store::Rollups<'_>> {
        self.inner.rollups()
    }

    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)?;
        self.queue(id, 0, Work::Deleted);
        Ok(())
    }

    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let (seq, result) = self.inner.delete_seq(id);
        if seq.is_some() {
            self.queue(id, 0, Work::Deleted);
        }
        (seq, result)
    }

    fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
        self.inner.thread_epoch(id)
    }

    fn thread_incarnation(&self, id: &ThreadId) -> Option<u64> {
        self.inner.thread_incarnation(id)
    }

    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }

    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        self.inner.read_after(id, after)
    }

    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }

    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        self.inner.read_page_cursor(id, before, limit)
    }

    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<crate::store::SizedPageResult> {
        self.inner.read_page_sized(id, before, limit)
    }

    fn find_in_thread(
        &self,
        id: &ThreadId,
        query: &str,
        upto_seq: Option<u64>,
        source_thread_id: Option<&ThreadId>,
        max_bytes: usize,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> StoreResult<crate::store::ThreadFindScan> {
        self.inner
            .find_in_thread(id, query, upto_seq, source_thread_id, max_bytes, cancelled)
    }

    fn read_after_bounded_sized(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<Option<Vec<(LogLine, usize)>>> {
        self.inner
            .read_after_bounded_sized(id, after, max_events, max_bytes)
    }

    fn read_after_bounded(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<crate::store::ReadAfterBounded> {
        self.inner
            .read_after_bounded(id, after, max_events, max_bytes)
    }

    fn read_blob(&self, id: &ThreadId, blob: &goat2_contracts::BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }

    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &goat2_contracts::BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.inner.read_blob_bounded(id, blob, max_bytes)
    }

    fn put_blob(
        &self,
        id: &ThreadId,
        name_hint: &str,
        bytes: &[u8],
    ) -> StoreResult<goat2_contracts::BlobRef> {
        self.inner.put_blob(id, name_hint, bytes)
    }
    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&std::path::Path),
    ) -> StoreResult<()> {
        self.inner.with_thread_write_gate(id, write)
    }
    fn write_refusal(&self) -> Option<String> {
        self.inner.write_refusal()
    }
    fn with_thread_held(
        &self,
        id: &ThreadId,
        read: &mut dyn FnMut(&std::path::Path),
    ) -> StoreResult<()> {
        self.inner.with_thread_held(id, read)
    }

    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }

    fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: goat2_contracts::LaunchLineage,
    ) -> StoreResult<Option<ThreadCard>> {
        self.inner.backfill_launched_by(id, launched_by)
    }

    fn update_repository_metadata(
        &self,
        id: &ThreadId,
        repository_key: Option<String>,
        root_commit_sha: Option<String>,
        checkout: Option<goat2_contracts::CardCheckout>,
    ) -> StoreResult<bool> {
        self.inner
            .update_repository_metadata(id, repository_key, root_commit_sha, checkout)
    }

    fn index_complete(&self) -> bool { self.inner.index_complete() }
    fn flush(&self) -> StoreResult<()> { self.inner.flush() }
    fn set_flush_waker(&self, waker: crate::store::StoreFlushWaker) -> bool { self.inner.set_flush_waker(waker) }
    // Cold storage changes no line or blob a read returns; forwarded so the host never hits empty defaults.
    fn cold_candidates(&self, policy: &crate::store::ColdPolicy) -> Vec<ThreadId> { self.inner.cold_candidates(policy) }
    fn compact_cold_thread(&self, id: &ThreadId, policy: &crate::store::ColdPolicy) -> StoreResult<crate::store::ColdReport> { self.inner.compact_cold_thread(id, policy) }
    fn event_log_id(&self) -> Option<String> { self.inner.event_log_id() }
    fn holds_cursor(&self, sequence: u64, event_log_id: Option<&str>) -> bool { self.inner.holds_cursor(sequence, event_log_id) }
    fn holds_thread_cursor(&self, id: &ThreadId, sequence: u64, event_log_id: Option<&str>) -> bool { self.inner.holds_thread_cursor(id, sequence, event_log_id) }
    fn cards_after_with_event_log(&self, after: Option<&goat2_contracts::CardCursor>, event_log_id: Option<&str>) -> crate::store::CardsAfter { self.inner.cards_after_with_event_log(after, event_log_id) }
    fn thread_lineage(&self, id: &ThreadId) -> Option<crate::store::ThreadLineage> { self.inner.thread_lineage(id) }
    fn prune_old_steps(&self, policy: &crate::store::StepRetentionPolicy, now_ms: i64, max_batches: u32, stop: &dyn Fn() -> bool) -> StoreResult<crate::store::StepRetentionReport> { self.inner.prune_old_steps(policy, now_ms, max_batches, stop) }
    fn drain_write_pipeline(&self, budget: std::time::Duration) -> crate::store::DrainReport { self.inner.drain_write_pipeline(budget) }
}

/// One search on a blocking thread (the index reads SQLite), for every caller: the UI's
/// `search_threads` frame ([super::ws]) and [crate::core::Host::search_threads].
pub async fn run_search(
    index: Arc<SearchIndex>,
    req: SearchRequest,
) -> SearchResult<SearchResults> {
    tokio::task::spawn_blocking(move || index.search(&req))
        .await
        .unwrap_or_else(|e| Err(SearchError::Store(e.to_string())))
}

/// Start-up catch-up, awaited before the host takes commands (off the async runtime). It reads only the
/// threads the index is behind (usually the few the store settled at open), and nothing outlives
/// the host holding the store lock.
pub async fn catch_up_at_start(index: Arc<SearchIndex>, store: Arc<dyn ThreadStore>) {
    match tokio::task::spawn_blocking(move || index.catch_up(&*store)).await {
        Ok(Ok(report)) => tracing::info!(?report, "search index caught up"),
        Ok(Err(why)) => tracing::warn!(%why, "search index catch-up failed"),
        Err(why) => tracing::warn!(%why, "search index catch-up stopped"),
    }
}

#[cfg(test)]
mod lineage_forwarding_tests {
    use super::*;
    use crate::store::LaneAStore;

    #[test]
    fn searching_store_forwards_event_log_lineage_and_rejects_ghost_event_log_id() {
        let dir = tempfile::tempdir().unwrap();
        let lane = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let idx = SearchIndex::open(dir.path()).unwrap();
        let wrapped: Arc<dyn ThreadStore> = Arc::new(SearchingStore::new(lane.clone(), idx));
        let boot_id = wrapped.event_log_id().expect("SearchingStore must forward event_log_id");
        assert_eq!(boot_id, lane.event_log_id().unwrap());
        assert!(wrapped.holds_cursor(0, Some(&boot_id)));
        assert!(!wrapped.holds_cursor(0, Some("deadbeefdeadbeef")));
        assert!(wrapped.drain_write_pipeline(std::time::Duration::from_secs(1)).completed_in_budget);
    }
}
