//! Thread store seam over `goat2-thread-store` (lane A).
//!
//! The host uses [ThreadStore]; [LaneAStore] implements it with lane A's `Store` (per-thread
//! folders, `cards.sqlite`, batched card writes, startup settlement, blobs). Lane A's API is
//! synchronous: body reads (`read_after`, `read_page`, `latest_checkpoint_seq`) may block and
//! are called from `spawn_blocking`; appends are short and called inline.
//!
//! The store writes `checkpoint` itself after every `run.finished` and settles runs left active
//! when it opens (`StartupReport.settled`); the host never writes either.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{
    BlobRef, CardCursor, Epoch, Fold, LogEvent, LogLine, ResetReason, RunId, ThreadCard,
    ThreadCreated, ThreadCursor, ThreadId,
};
/// A live card from the store's card channel ([ThreadStore::subscribe_cards]).
pub use goat2_thread_store::CardUpdate as StoreCardUpdate;

mod lane_a;
#[allow(unused_imports, reason = "the parent re-exports what lane_a defines")]
use lane_a::*;
mod cold_pass;
pub use cold_pass::*;
mod cold_loop;
pub use cold_loop::{ColdGateAnswer, ColdTick, spawn_cold_maintenance};

#[cfg(test)]
mod cold_pass_tests;
#[cfg(test)]
mod tests;

/// The store's thread status counts ([ThreadStore::card_status_counts]).
pub use goat2_thread_store::CardStatusCounts;
/// Fault hooks of lane A's store, for tests that drive the write gate through the host.
#[cfg(any(test, feature = "test-support"))]
pub use goat2_thread_store::Faults as StoreFaults;
pub use goat2_thread_store::FlushWaker as StoreFlushWaker;
/// Exact thread counts per group (lane A `Store::rollups`).
pub use goat2_thread_store::rollups::{ReadState, RollupIndex, RollupRows, is_news, is_news_for};
/// Removing a connector's data from a thread (lane A `Store::purge_connector_data`).
pub use goat2_thread_store::{
    Asked, ConnectorPurge, ConnectorPurgeReport, DrainReport, EventLogLineage, EventLogRun,
    LINEAGE_LRU_CAPACITY, MAX_EVENT_LOG_RUNS, PrunedStep, SHUTDOWN_DRAIN_BUDGET,
    StepRetentionPolicy, StepRetentionReport, ThreadLineage, read_copied_log, sqlite_space,
};
/// Cold storage of idle threads (lane A `Store::compact_cold_thread`).
pub use goat2_thread_store::{ColdPolicy, ColdReport};
pub use goat2_thread_store::{FirstCards, GroupCards, Rollups};
pub use goat2_thread_store::{Result as StoreResult, StartupReport, StoreError};
use goat2_thread_store::{Store, StoreOptions};

/// Request id of the resend request for an unknown run (`resend:<runId>`).
pub use goat2_thread_store::fold::resend_request_id;

/// What an append produced.
#[derive(Debug, Clone)]
pub struct Appended {
    pub lines: Vec<LogLine>,
    pub card: ThreadCard,
    pub fold: Fold,
}

/// Cards changed after a cursor, or every card with a reset.
#[derive(Debug, Clone)]
pub struct CardsAfter {
    pub reset: Option<ResetReason>,
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
}

/// A `(line, raw_jsonl_bytes)` pair returned by [ThreadStore::read_page_sized].
pub type SizedLogLine = (LogLine, usize);

/// Return payload of [ThreadStore::read_page_sized]: `(lines_with_bytes, has_more, first_seq)`.
pub type SizedPageResult = (Vec<SizedLogLine>, bool, Option<u64>);

/// Result of [ThreadStore::read_after_bounded].
#[derive(Debug, Clone)]
pub enum ReadAfterBounded {
    /// Every line with `seq > after`, oldest first.
    Lines(Vec<LogLine>),
    /// Reading past `after` exceeded `max_events` or `max_bytes`.
    Exceeded,
}

fn no_purge() -> StoreError {
    StoreError::Io(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this store cannot remove connector data",
    ))
}

/// What [ThreadStore::recover_thread] did ([goat2_thread_store::RecoveredThread]).
#[derive(Debug, Clone)]
pub struct RecoveredThread {
    /// The lines that settled what was cut off, to publish. None when nothing was open.
    pub settled: Option<Appended>,
    /// Set when the log is now under another epoch: its readers must read it again.
    pub new_epoch: Option<Epoch>,
}

/// The store operations the host uses.
pub trait ThreadStore: Send + Sync + 'static {
    /// Put a thread whose write failed back in use without reopening the store (#7241). Its engine
    /// is stopped. An error leaves it out of use, to be tried again.
    fn recover_thread(&self, _id: &ThreadId) -> StoreResult<RecoveredThread> {
        Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this store cannot recover a thread",
        )))
    }
    /// These checks do not prove the previous admission owner has terminated.
    fn recovery_boundary(&self, _id: &ThreadId) -> StoreResult<ThreadCursor> {
        Err(StoreError::InvalidCursor(
            "checked recovery unavailable".into(),
        ))
    }
    fn recovery_scan(
        &self,
        _id: &ThreadId,
        _lower: &ThreadCursor,
    ) -> StoreResult<(ThreadCursor, Vec<Vec<u8>>)> {
        Err(StoreError::InvalidCursor(
            "checked recovery unavailable".into(),
        ))
    }
    fn append_recovery_checked(
        &self,
        _id: &ThreadId,
        _boundary: &ThreadCursor,
        _events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        Err(StoreError::InvalidCursor(
            "checked recovery unavailable".into(),
        ))
    }
    /// Decide and append on a verified incarnation under the store's slot lock.
    /// Implementations without this atomic operation must refuse it.
    fn append_recovery_decided(
        &self,
        _id: &ThreadId,
        _boundary: &ThreadCursor,
        _build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        Err(StoreError::InvalidCursor(
            "checked recovery unavailable".into(),
        ))
    }
    /// Card index generation, new on every start.
    fn index_epoch(&self) -> Epoch;
    /// Active boot's cryptographically random 64-bit hex event-log lineage ID, when persisted.
    fn event_log_id(&self) -> Option<String> {
        None
    }
    /// Returns `true` when the store still holds global `(sequence, event_log_id)` without rollback.
    fn holds_cursor(&self, _sequence: u64, _event_log_id: Option<&str>) -> bool {
        true
    }
    /// Returns `true` when `(sequence, event_log_id)` is valid for thread `id` without rollback.
    fn holds_thread_cursor(
        &self,
        id: &ThreadId,
        sequence: u64,
        _event_log_id: Option<&str>,
    ) -> bool {
        self.last_seq(id).is_some_and(|last| sequence <= last)
    }
    /// Changed cards after `(after, event_log_id)`, forcing a full reset if `holds_cursor` fails.
    fn cards_after_with_event_log(
        &self,
        after: Option<&CardCursor>,
        event_log_id: Option<&str>,
    ) -> CardsAfter {
        if let Some(cursor) = after
            && !self.holds_cursor(cursor.card_seq, event_log_id)
        {
            let mut full = self.cards_after(None);
            full.reset = Some(ResetReason::EpochChanged);
            return full;
        }
        self.cards_after(after)
    }
    /// Resolve a thread's immutable lineage via the bounded LRU cache when supported.
    fn thread_lineage(&self, _id: &ThreadId) -> Option<ThreadLineage> {
        None
    }
    /// Prune eligible completed tool outputs/reasoning under recursive protection.
    fn prune_old_steps(
        &self,
        _policy: &StepRetentionPolicy,
        _now_ms: i64,
        _max_batches: u32,
        _stop: &dyn Fn() -> bool,
    ) -> StoreResult<StepRetentionReport> {
        Ok(StepRetentionReport::default())
    }
    /// Drain pending writes within `budget` during host shutdown so completed answers flush cleanly.
    fn drain_write_pipeline(&self, _budget: std::time::Duration) -> DrainReport {
        let ok = self.flush().is_ok();
        DrainReport {
            completed_in_budget: ok,
            ..DrainReport::default()
        }
    }
    /// Create the folder and write the header plus `thread.created` (seq 1).
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended>;
    /// Append events in order; the store assigns seq and `at`, validates and folds. Batches with
    /// `run.started` (the send boundary) are on disk when this returns.
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended>;
    /// [ThreadStore::append] only if the thread is still at `expected` (its epoch and last seq);
    /// `Ok(None)` (nothing written) when another write came first or the thread is gone or was
    /// made again under the same id. Lets a decision made on a card commit only on that same
    /// card (thread actions, timers): pass [card_cursor] of the card decided on.
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Not atomic: stores used in tests only. [LaneAStore] overrides it atomically.
        if self.card(id).map(|c| card_cursor(&c)).as_ref() != Some(expected) {
            return Ok(None);
        }
        self.append(id, events).map(Some)
    }
    /// Read the thread's card, build the events from it and append them as one step, so the
    /// events are decided on the card they commit on; `Ok(None)` when `build` returns nothing.
    /// [LaneAStore] holds its per-thread write lock across the read and the append.
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        // Not atomic: stores used in tests only. [LaneAStore] overrides it atomically.
        let card = self
            .card(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let events = build(&card);
        if events.is_empty() {
            return Ok(None);
        }
        self.append(id, events).map(Some)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard>;
    /// [ThreadStore::card] with a failed first-touch read returned as an error instead of
    /// `None`, for callers that must tell a deleted thread from an unreadable one (search).
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        Ok(self.card(id))
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold>;
    /// Read a thread's card and fold at the same log position. `[LaneAStore]` overrides this
    /// atomically under the thread's slot lock.
    fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, Fold)> {
        Some((self.card(id)?, self.fold(id)?))
    }
    /// [ThreadStore::fold] with a failed read returned as an error instead of `None`, for
    /// callers that must tell a deleted thread from an unreadable one (the inbox).
    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<Fold>> {
        Ok(self.fold(id))
    }
    /// Whether the thread's queue waits for a person's answer to an ambiguous delivery
    /// ([goat2_host_kit::stranded_queue::resend_blocked_in]). A running thread asks after every
    /// streamed event, so [LaneAStore] answers without copying the fold.
    fn resend_blocked(&self, id: &ThreadId) -> bool {
        self.fold(id)
            .is_some_and(|fold| goat2_host_kit::stranded_queue::resend_blocked_in(&fold))
    }
    /// Every card, ordered by `cardSeq`.
    fn cards(&self) -> Vec<ThreadCard>;
    fn card_count(&self) -> usize {
        self.cards().len()
    }
    /// Whether `pred` holds for any card. [LaneAStore] runs it under its card lock and copies no
    /// card, so `pred` may look only at the card it is given and must not call this store.
    fn any_card(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> bool {
        self.cards().iter().any(pred)
    }
    /// The cards `pred` holds for, ordered by `cardSeq`. Same rule for `pred` as in
    /// [Self::any_card]; [LaneAStore] copies only the matches.
    fn cards_where(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        let mut cards = self.cards();
        cards.retain(pred);
        cards
    }
    /// Memory-only O(K) lookup of indexed cards by ID, ordered by `cardSeq` (zero cold-log I/O).
    fn cards_by_ids(&self, ids: &[ThreadId]) -> Vec<ThreadCard> {
        if ids.is_empty() {
            return Vec::new();
        }
        let wanted: std::collections::HashSet<&ThreadId> = ids.iter().collect();
        self.cards()
            .into_iter()
            .filter(|card| wanted.contains(&card.id))
            .collect()
    }
    /// Total open asks and resends across local cards, summed without cloning cards when supported.
    fn local_open_asks_count(&self) -> u32 {
        self.cards()
            .into_iter()
            .filter(|card| card.machine.is_none())
            .fold(0u32, |acc, card| {
                acc.saturating_add(card.open_asks)
                    .saturating_add(card.open_resends.unwrap_or(0))
            })
    }
    /// Unarchived threads by status, as a peer's host status reports them ([CardStatusCounts]).
    /// A store that keeps them as cards change answers in O(1) without copying a card; this
    /// default walks [Self::cards].
    fn card_status_counts(&self) -> CardStatusCounts {
        CardStatusCounts::of_cards(&self.cards())
    }
    /// Stop the store's background workers for good (host shutdown): afterwards none of them
    /// holds the store, so its data folder lock goes with the host's last handle. Blocking: call
    /// it off the async runtime. False when one did not stop in time. Default: nothing to stop.
    fn stop_background_work(&self) -> bool {
        true
    }
    /// Cards with `cardSeq` after the cursor; every card + a reset when the cursor is from
    /// another epoch, past the end or before a deletion.
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter;
    /// The newest `cardSeq` numbered so far (the cursor [ThreadStore::cards_after] answers).
    fn card_head(&self) -> u64 {
        self.cards_after(None).cursor.card_seq
    }
    /// [ThreadStore::cards_after] plus a live channel registered in the same step: every card the
    /// store numbers after the read (and every deletion) arrives on it in cardSeq order. The store
    /// drops a channel that is full; its receiver then reads what it holds, then `Disconnected`.
    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>);
    /// Exact thread counts per group, and the first cards, pages and group reads that need no walk over the cards
    /// (lane A `Store::rollups`). None: this store keeps none, and the host serves no zero-idle first answer.
    fn rollups(&self) -> Option<goat2_thread_store::Rollups<'_>> {
        None
    }
    fn delete(&self, id: &ThreadId) -> StoreResult<()>;
    /// [Self::delete], also answering the `cardSeq` of the card removal when the thread left
    /// the index (an error reported after that included). Stores that cannot tell answer `None`.
    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        (None, self.delete(id))
    }
    /// Atomically restore a soft-deleted thread from a staged directory under `threads/`,
    /// preserving original log epoch, sequence boundaries, timestamps, and thread files.
    fn restore_from_staged_dir(
        &self,
        _id: &ThreadId,
        _staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "staged thread restore is not supported by this store",
        )))
    }
    /// The blobs only lines this purge changes use, and the questions it replaces (lane A
    /// `Store::prepare_connector_purge`).
    fn prepare_connector_purge(
        &self,
        _id: &ThreadId,
        _purge: &ConnectorPurge,
    ) -> StoreResult<(Vec<String>, Asked)> {
        Err(no_purge())
    }
    /// Rewrite the thread without the connector's data (lane A `Store::purge_connector_data`).
    /// A store that also keeps its text elsewhere replaces that copy before this returns.
    fn purge_connector_data(
        &self,
        _id: &ThreadId,
        _purge: &ConnectorPurge,
        _files: &[String],
    ) -> StoreResult<ConnectorPurgeReport> {
        Err(no_purge())
    }
    /// Clear what deleted rows left in this store's database files. False: a file was busy and must
    /// be cleared later.
    fn scrub_after_purge(&self) -> StoreResult<bool> {
        Err(no_purge())
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch>;
    /// The thread's incarnation (lane A `Store::incarnation`): changes whenever the thread is
    /// deleted and created or restored again under the same id. `None` when the thread is
    /// missing or the store cannot tell, so a reader must not keep what it read across calls.
    fn thread_incarnation(&self, _id: &ThreadId) -> Option<u64> {
        None
    }
    /// Last written seq.
    fn last_seq(&self, id: &ThreadId) -> Option<u64>;
    /// Lines with `seq > after`, oldest first.
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>>;
    /// Up to `limit` lines with `seq < before`, oldest first, and whether older lines exist.
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)>;
    /// Like `read_page`, retaining the scanned cursor even for unknown event types.
    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        let (lines, more) = self.read_page(id, before, limit)?;
        let first = lines.first().map(|line| line.seq);
        Ok((lines, more, first))
    }
    /// Like `read_page_cursor`, carrying each line's raw JSONL byte size (`raw.len() + 1`).
    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<SizedPageResult> {
        let (lines, more, first) = self.read_page_cursor(id, before, limit)?;
        let sized = lines
            .into_iter()
            .map(|line| {
                let bytes = serde_json::to_vec(&line).map_or(0, |v| v.len() + 1);
                (line, bytes)
            })
            .collect();
        Ok((sized, more, first))
    }
    /// Scan a single thread's persisted log for `find_in_thread` (`Cmd+F`), optionally bounded by
    /// `upto_seq` (for inherited fork history) and respecting `cancelled`.
    fn find_in_thread(
        &self,
        id: &ThreadId,
        query: &str,
        upto_seq: Option<u64>,
        source_thread_id: Option<&ThreadId>,
        max_bytes: usize,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> StoreResult<goat2_thread_store::ThreadFindScan> {
        let lines = self.read_after(id, 0)?;
        Ok(goat2_thread_store::find::find_in_lines(
            &lines,
            query,
            upto_seq,
            source_thread_id,
            max_bytes,
            cancelled,
        ))
    }
    /// Lines with `seq > after`, oldest first, with each line's raw JSONL byte size, or `Ok(None)`
    /// as soon as more than `max_events` lines or `max_bytes` raw bytes lie after `after`.
    fn read_after_bounded_sized(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<Option<Vec<(LogLine, usize)>>> {
        let Some(head) = self.last_seq(id) else {
            return Err(StoreError::ThreadMissing(id.to_string()));
        };
        if after >= head {
            return Ok(Some(Vec::new()));
        }
        let page_limit = max_events.saturating_add(1).clamp(1, PAGE as usize);
        let mut pages: Vec<Vec<(LogLine, usize)>> = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut before = head.saturating_add(1);
        while before > after.saturating_add(1) {
            let (lines, more, first) = self.read_page_sized(id, before, page_limit)?;
            let Some(first) = first.filter(|f| *f < before) else {
                break;
            };
            let mut kept = Vec::new();
            for (line, line_bytes) in lines {
                if line.seq > after {
                    count += 1;
                    bytes += line_bytes;
                    if count > max_events || bytes > max_bytes {
                        return Ok(None);
                    }
                    kept.push((line, line_bytes));
                }
            }
            if !kept.is_empty() {
                pages.push(kept);
            }
            if !more || first <= after.saturating_add(1) {
                break;
            }
            before = first;
        }
        let mut out = Vec::with_capacity(count);
        for page in pages.into_iter().rev() {
            out.extend(page);
        }
        Ok(Some(out))
    }
    /// Lines with `seq > after`, oldest first, stopping immediately with [ReadAfterBounded::Exceeded]
    /// as soon as more than `max_events` lines or `max_bytes` raw bytes lie after `after`.
    fn read_after_bounded(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<ReadAfterBounded> {
        match self.read_after_bounded_sized(id, after, max_events, max_bytes)? {
            Some(lines) => Ok(ReadAfterBounded::Lines(
                lines.into_iter().map(|(line, _)| line).collect(),
            )),
            None => Ok(ReadAfterBounded::Exceeded),
        }
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>>;
    /// Read no more than the supplied limit and verify the blob's recorded length.
    /// Implementations without bounded reads fail closed.
    fn read_blob_bounded(
        &self,
        _id: &ThreadId,
        _blob: &BlobRef,
        _max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        Err(goat2_thread_store::StoreError::InvalidEvent(
            "bounded blob reads are unsupported by this store".into(),
        ))
    }

    /// Store bytes as a new blob of this thread (the asset service's thread files).
    fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> StoreResult<BlobRef> {
        let _ = (id, name_hint, bytes);
        Err(StoreError::Io(std::io::Error::other(
            "this store keeps no blobs",
        )))
    }
    /// Run `write` on the thread's folder under the store's write gate (lane A
    /// `Store::with_thread_write_gate`): the thread's lock is held, the store is writable and the
    /// hot log passed the same identity check an append makes, for the whole of `write`. A refusal
    /// is the append's error and `write` does not run. Every write into a thread folder from
    /// outside the store (assets, uploads, checkpoints, the terminal marker) goes through here.
    ///
    /// Lock rule: `write` must not call back into this store for the same thread; the thread's lock
    /// is not reentrant and the call would deadlock.
    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&Path),
    ) -> StoreResult<()> {
        let _ = (id, write);
        Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this store has no thread write gate",
        )))
    }
    /// Why no thread write can succeed in this data folder now (lane A `Store::write_refusal`): a
    /// read-only store or an unsupported volume. Checked before anything is staged for the store.
    fn write_refusal(&self) -> Option<String> {
        None
    }
    /// Run `read` on the thread's folder while the store holds the thread's lock and no compaction
    /// of it runs (lane A `Store::with_thread_held`): nothing the store does changes the folder
    /// meanwhile, and no writable log is needed. A store without such a lock answers Unsupported
    /// and does not call `read`. Same lock rule as [Self::with_thread_write_gate].
    fn with_thread_held(&self, id: &ThreadId, read: &mut dyn FnMut(&Path)) -> StoreResult<()> {
        let _ = (id, read);
        Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this store has no thread lock to hold",
        )))
    }
    /// Seq of the latest `checkpoint` line.
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>>;
    /// Run id of the latest `run.started` line (`None` when the thread never ran).
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>>;
    /// Backfill `launched_by` onto a legacy top-level thread card whose `parent` and `launched_by`
    /// are both absent. Persists to `card.json` and the card index and emits `CardUpdate::Changed`
    /// without touching log sequence numbers.
    fn backfill_launched_by(
        &self,
        _id: &ThreadId,
        _launched_by: goat2_contracts::LaunchLineage,
    ) -> StoreResult<Option<ThreadCard>> {
        Ok(None)
    }
    /// Persist the owning host's confirmed repository identity (`repository_key`, `root_commit_sha`,
    /// `checkout`) onto the card cache (`card.json` + SQLite index) as one atomic generation without
    /// mutating the thread log or `updated_at`.
    fn update_repository_metadata(
        &self,
        _id: &ThreadId,
        _repository_key: Option<String>,
        _root_commit_sha: Option<String>,
        _checkout: Option<goat2_contracts::CardCheckout>,
    ) -> StoreResult<bool> {
        Ok(false)
    }
    /// True when the card index loaded every thread folder cleanly; false when one or more
    /// folders could not be indexed and must not be treated as deleted.
    fn index_complete(&self) -> bool {
        true
    }

    /// Write batched in-run card updates (called on a timer).
    fn flush(&self) -> StoreResult<()>;

    /// Register the callback this store makes whenever something waits for [Self::flush], so the
    /// host's flusher can sleep while nothing does (P4-B, 0 Hz idle). false (default): the store
    /// has no such signal and the host flushes it on a timer.
    fn set_flush_waker(&self, _waker: StoreFlushWaker) -> bool {
        false
    }

    /// Threads idle long enough under `policy` that were not made cold at their current head in
    /// this process, oldest change first (lane A `Store::cold_candidates`; cheap, in memory).
    /// Empty for a store without cold storage.
    fn cold_candidates(&self, _policy: &ColdPolicy) -> Vec<ThreadId> {
        Vec::new()
    }

    /// Seal the history and pack the tool output blobs of thread `id` when it is cold under
    /// `policy` (lane A `Store::compact_cold_thread`): blocking file I/O, call it from
    /// `spawn_blocking`. Every read returns the same bytes afterwards. A store without cold
    /// storage refuses it.
    fn compact_cold_thread(&self, _id: &ThreadId, _policy: &ColdPolicy) -> StoreResult<ColdReport> {
        Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this store keeps no cold storage",
        )))
    }
}

/// [ThreadStore] over lane A's `goat2_thread_store::Store`.
pub struct LaneAStore {
    /// Shared with the store's compaction worker, which holds it weakly between compactions.
    store: Arc<Store>,
    /// One write lock per thread, held across every append so [ThreadStore::append_if] checks
    /// the card and appends as one step, and by delete. An entry lives while a [WriteLock] for
    /// it does (every writer of an id meets the same lock), and goes with the last one, so the
    /// map holds only threads being written now. The fold comes from lane A's `Store::fold` and
    /// `Appended.fold` (kept in its card.json and slot), so no write re-reads a thread's log;
    /// the host's own fold cache, which replayed the log on a cold thread, is gone (P5-T).
    writes: WriteLocks,
}

type WriteLocks = Arc<Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>>;

/// One thread's write lock, from [LaneAStore::write_lock]. Lock it through `Deref`; dropping
/// the last handle of an id (after its guard) removes the id's map entry. Handles are only made
/// and released under the map lock, so the count checked there is exact: two last handles
/// dropped at once see 3 and then 2, never 3 twice.
pub(crate) struct WriteLock {
    writes: WriteLocks,
    id: ThreadId,
    lock: Arc<Mutex<()>>,
}

impl std::ops::Deref for WriteLock {
    type Target = Mutex<()>;

    fn deref(&self) -> &Mutex<()> {
        &self.lock
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let mut map = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        // This handle's reference is taken out and released while the map lock is held.
        let lock = std::mem::take(&mut self.lock);
        // The map's reference and this one: no other writer holds or waits for the lock.
        if Arc::strong_count(&lock) == 2
            && map
                .get(&self.id)
                .is_some_and(|held| Arc::ptr_eq(held, &lock))
        {
            map.remove(&self.id);
        }
        drop(lock);
        drop(map);
    }
}

const PAGE: u32 = 512;

impl LaneAStore {
    /// Underlying store handle for fault-injection integration tests (mirrors `goat2_thread_store::testing`).
    #[doc(hidden)]
    pub fn raw_store(&self) -> &Store {
        &self.store
    }

    /// The newest line `pick` maps to a value, read backwards a page at a time. Pages on by the
    /// oldest seq scanned (`Page.first_seq`), so a page of only skipped lines (event types this
    /// build does not know) still moves on to older pages.
    fn latest_line<T>(
        &self,
        id: &ThreadId,
        pick: impl Fn(&LogLine) -> Option<T>,
    ) -> StoreResult<Option<T>> {
        let Some(head) = self.last_seq(id) else {
            return Ok(None);
        };
        let mut before = head + 1;
        loop {
            let page = self.store.read_page(id, before, PAGE)?;
            if let Some(found) = page.lines.iter().rev().find_map(&pick) {
                return Ok(Some(found));
            }
            match page.first_seq {
                Some(first) if page.has_more && first < before => before = first,
                _ => return Ok(None),
            }
        }
    }

    /// Open `<data_dir>`: lane A settles runs left active and reports them.
    ///
    /// `Store::open` itself waits up to [goat2_thread_store::LOCK_WAIT] for a held `store.lock`
    /// (a child mid fork/exec briefly shares it) and unlocks explicitly when a store drops, so a
    /// store dropped a moment ago is not refused while this process spawns children. A real second
    /// holder (another host) is still refused, `LOCK_WAIT` later.
    pub fn open(data_dir: &Path) -> StoreResult<(Self, StartupReport)> {
        Self::open_with(data_dir, StoreOptions::default())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn open_with_options(
        data_dir: &Path,
        options: StoreOptions,
    ) -> StoreResult<(Self, StartupReport)> {
        Self::open_with(data_dir, options)
    }

    /// [LaneAStore::open] without fsync, for tests that generate large fixtures (lane A's
    /// `StoreOptions::fsync`: off only for generated fixtures). 10,000 creates with fsync take
    /// minutes on macOS.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_unsynced(data_dir: &Path) -> StoreResult<(Self, StartupReport)> {
        Self::open_with(
            data_dir,
            StoreOptions {
                fsync: false,
                ..StoreOptions::default()
            },
        )
    }

    fn open_with(data_dir: &Path, options: StoreOptions) -> StoreResult<(Self, StartupReport)> {
        let (store, report) = Store::open(data_dir, options)?;
        let store = Arc::new(store);
        // Compactions planned by appends run on the store's own worker thread, never on the
        // async worker thread that appended.
        if !store.start_background_compaction() {
            tracing::warn!(
                "the thread store's compaction worker did not start: appends compact inline"
            );
        }
        Ok((
            Self {
                store,
                writes: WriteLocks::default(),
            },
            report,
        ))
    }

    /// The per-thread write lock. The map and the `()` guards hold no state a panicking writer
    /// could leave half-written, so a poisoned lock is recovered instead of failing every later
    /// write to the thread.
    fn write_lock(&self, id: &ThreadId) -> WriteLock {
        let lock = self
            .writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.clone())
            .or_default()
            .clone();
        WriteLock {
            writes: self.writes.clone(),
            id: id.clone(),
            lock,
        }
    }

    /// Threads with a write lock entry now (tests: entries go with their last writer).
    #[cfg(test)]
    fn write_lock_entries(&self) -> usize {
        self.writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Change the injected faults of lane A's store (tests of the write gate through the host).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_faults(&self, faults: StoreFaults) {
        goat2_thread_store::testing::set_faults(&self.store, faults);
    }

    fn append_locked(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let appended = self.store.append(id, events)?;
        Ok(Appended {
            lines: appended.lines,
            card: appended.card,
            fold: appended.fold,
        })
    }
}

/// Current cursor of a thread.
pub fn thread_cursor(store: &dyn ThreadStore, id: &ThreadId) -> Option<ThreadCursor> {
    Some(ThreadCursor {
        epoch: store.thread_epoch(id)?,
        seq: store.last_seq(id)?,
    })
}

/// The thread position a card was folded at (its epoch and `appliedSeq`), for
/// [ThreadStore::append_if].
pub fn card_cursor(card: &ThreadCard) -> ThreadCursor {
    ThreadCursor {
        epoch: card.epoch.clone(),
        seq: card.applied_seq,
    }
}
