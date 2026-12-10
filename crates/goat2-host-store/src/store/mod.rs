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
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    BlobRef, CardCursor, Epoch, Fold, LogEvent, LogLine, ResetReason, RunId, ThreadCard,
    ThreadCreated, ThreadCursor, ThreadId,
};
/// A live card from the store's card channel ([ThreadStore::subscribe_cards]).
pub use goat2_thread_store::CardUpdate as StoreCardUpdate;
/// Fault hooks of lane A's store, for tests that drive the write gate through the host.
#[cfg(any(test, feature = "test-support"))]
pub use goat2_thread_store::Faults as StoreFaults;
pub use goat2_thread_store::FlushWaker as StoreFlushWaker;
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

/// The store operations the host uses.
pub trait ThreadStore: Send + Sync + 'static {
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
    /// Every card, ordered by `cardSeq`.
    fn cards(&self) -> Vec<ThreadCard>;
    fn card_count(&self) -> usize {
        self.cards().len()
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
}

/// [ThreadStore] over lane A's `goat2_thread_store::Store`.
pub struct LaneAStore {
    store: Store,
    /// One write lock per thread, held across every append so [ThreadStore::append_if] checks
    /// the card and appends as one step, and by delete. Entries are never removed, so every
    /// writer of an id always meets the same lock (one small entry per thread ever seen in this
    /// process). The fold comes from lane A's `Store::fold` and
    /// `Appended.fold` (kept in its card.json and slot), so no write re-reads a thread's log;
    /// the host's own fold cache, which replayed the log on a cold thread, is gone (P5-T).
    writes: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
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
        Ok((
            Self {
                store,
                writes: Mutex::new(HashMap::new()),
            },
            report,
        ))
    }

    fn write_lock(&self, id: &ThreadId) -> Arc<Mutex<()>> {
        self.writes
            .lock()
            .expect("writes")
            .entry(id.clone())
            .or_default()
            .clone()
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

impl ThreadStore for LaneAStore {
    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.store
            .append_recovery_decided(id, boundary, build)
            .map(|out| {
                out.map(|result| Appended {
                    lines: result.lines,
                    card: result.card,
                    fold: result.fold,
                })
            })
    }
    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<ThreadCursor> {
        self.store.recovery_boundary(id)
    }
    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> StoreResult<(ThreadCursor, Vec<Vec<u8>>)> {
        self.store.recovery_scan(id, lower)
    }
    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        let result = self.store.append_recovery_checked(id, boundary, events)?;
        Ok(Appended {
            lines: result.lines,
            card: result.card,
            fold: result.fold,
        })
    }
    fn index_epoch(&self) -> Epoch {
        self.store.index_epoch()
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        let card = self.store.create_thread(Some(id.clone()), created)?;
        let lines = self.store.read(id, None)?.lines;
        let fold = self.store.fold(id)?.unwrap_or_default();
        Ok(Appended { lines, card, fold })
    }

    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.store.restore_thread_dir(id, staged_dir)
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.append_locked(id, events)
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        // A store error (a failed first-touch read) is returned, not taken for a change.
        if self.store.card(id)?.map(|c| card_cursor(&c)).as_ref() != Some(expected) {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        let card = self
            .store
            .card(id)?
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let events = build(&card);
        if events.is_empty() {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.store.card(id).ok().flatten()
    }

    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.store.card(id)
    }

    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.store.fold(id).ok().flatten()
    }

    fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, Fold)> {
        self.store.card_and_fold(id).ok().flatten()
    }

    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<Fold>> {
        self.store.fold(id)
    }

    fn cards(&self) -> Vec<ThreadCard> {
        self.store.cards_after(None).cards
    }

    fn card_count(&self) -> usize {
        self.store.card_count()
    }

    fn local_open_asks_count(&self) -> u32 {
        self.store.local_open_asks_count()
    }

    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        let read = self.store.cards_after(after);
        CardsAfter {
            reset: read.reset,
            cards: read.cards,
            cursor: read.cursor,
        }
    }

    fn card_head(&self) -> u64 {
        self.store.card_head()
    }

    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
        let (read, rx) = self.store.subscribe_cards(after);
        (
            CardsAfter {
                reset: read.reset,
                cards: read.cards,
                cursor: read.cursor,
            },
            rx,
        )
    }

    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.delete_seq(id).1
    }

    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.store.delete_thread_seq(id)
    }

    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.card(id).map(|c| c.epoch)
    }

    fn thread_incarnation(&self, id: &ThreadId) -> Option<u64> {
        self.store.incarnation(id)
    }

    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.card(id).map(|c| c.applied_seq)
    }

    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        let Some(head) = self.last_seq(id) else {
            return Err(StoreError::ThreadMissing(id.to_string()));
        };
        let mut pages: Vec<Vec<LogLine>> = Vec::new();
        let mut total_len = 0usize;
        let mut before = head.saturating_add(1);
        while before > after.saturating_add(1) {
            let page = self.store.read_page(id, before, PAGE)?;
            // The oldest seq scanned, skipped lines included: a page of only lines this build
            // skips still pages on.
            let Some(first) = page.first_seq.filter(|f| *f < before) else {
                break;
            };
            let lines: Vec<LogLine> = page.lines.into_iter().filter(|l| l.seq > after).collect();
            total_len += lines.len();
            if !lines.is_empty() {
                pages.push(lines);
            }
            if !page.has_more || first <= after.saturating_add(1) {
                break;
            }
            before = first;
        }
        let mut out = Vec::with_capacity(total_len);
        for page in pages.into_iter().rev() {
            out.extend(page);
        }
        Ok(out)
    }

    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        let (lines, has_more, _) = self.read_page_cursor(id, before, limit)?;
        Ok((lines, has_more))
    }

    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        let head = self.last_seq(id).unwrap_or(0);
        let page = self.store.read_page(
            id,
            before.min(head + 1),
            limit.clamp(1, PAGE as usize) as u32,
        )?;
        Ok((page.lines, page.has_more, page.first_seq))
    }

    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<SizedPageResult> {
        let head = self.last_seq(id).unwrap_or(0);
        let page = self.store.read_page_sized(
            id,
            before.min(head + 1),
            limit.clamp(1, PAGE as usize) as u32,
        )?;
        let lines = page.lines.into_iter().zip(page.line_bytes).collect();
        Ok((lines, page.has_more, page.first_seq))
    }

    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.store.read_blob(id, blob)
    }

    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.store.read_blob_bounded(id, blob, max_bytes)
    }

    fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> StoreResult<BlobRef> {
        self.store.put_blob(id, name_hint, bytes)
    }

    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&Path),
    ) -> StoreResult<()> {
        self.store.with_thread_write_gate(id, |dir| write(dir))
    }

    fn write_refusal(&self) -> Option<String> {
        self.store.write_refusal()
    }

    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.latest_line(id, |l| {
            matches!(l.event, LogEvent::Checkpoint(_)).then_some(l.seq)
        })
    }

    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.latest_line(id, |l| match &l.event {
            LogEvent::RunStarted(started) => Some(started.run_id.clone()),
            _ => None,
        })
    }

    fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: goat2_contracts::LaunchLineage,
    ) -> StoreResult<Option<ThreadCard>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().expect("write");
        self.store.backfill_launched_by(id, launched_by)
    }

    fn index_complete(&self) -> bool {
        self.store.index_complete()
    }

    fn flush(&self) -> StoreResult<()> {
        self.store.flush()
    }

    fn set_flush_waker(&self, waker: StoreFlushWaker) -> bool {
        self.store.set_flush_waker(waker);
        true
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

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, InputAccepted, InputMode, InputSource, ModelSelection,
        RuntimeMode, ThreadKind,
    };

    #[test]
    fn concurrent_appends_keep_the_cached_fold_in_seq_order() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let id = ThreadId::new("t");
        store
            .create(
                &id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "t".into(),
                    project_id: None,
                    bot_id: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    parent: None,
                    launched_by: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "m".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let workers: Vec<_> = (0..8)
            .map(|w| {
                let (store, id) = (store.clone(), id.clone());
                std::thread::spawn(move || {
                    for i in 0..25 {
                        store
                            .append(
                                &id,
                                vec![LogEvent::InputAccepted(InputAccepted {
                                    context_records: Vec::new(),
                                    created_by: None,
                                    sender_thread_id: None,
                                    creation_source: None,
                                    input_id: format!("in_{w}_{i}").into(),
                                    from: InputSource::User,
                                    kind: None,
                                    source: None,
                                    request_hash: None,
                                    mode: InputMode::Followup,
                                    text: "x".into(),
                                    attachments: vec![],
                                    client_request_id: format!("k_{w}_{i}"),
                                    starts_run: false,
                                    model_override: None,
                                })],
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        let in_log: Vec<String> = store
            .read_after(&id, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) => Some(i.input_id.to_string()),
                _ => None,
            })
            .collect();
        let cached: Vec<String> = store
            .fold(&id)
            .unwrap()
            .queued_inputs
            .into_iter()
            .map(|q| q.input_id.to_string())
            .collect();
        assert_eq!(in_log.len(), 200);
        assert_eq!(cached, in_log, "the cache follows the log order");
    }
    /// A child being spawned shares this process's open files until it execs, the store lock
    /// included: reopening a just-dropped store must not be refused for it (seen as rare
    /// Locked / AlreadyRunning failures of tests that reopen a data dir while other tests spawn
    /// processes). Without Store::open's wait and unlock-on-drop about 7% of these reopens failed.
    #[cfg(unix)]
    #[test]
    fn reopening_a_dropped_store_is_not_refused_while_children_are_spawned() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let spawner = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut ran = 0;
                while !stop.load(Ordering::SeqCst) {
                    let status = std::process::Command::new("true").status();
                    assert!(status.is_ok_and(|s| s.success()), "a child must really run");
                    ran += 1;
                }
                ran
            })
        };
        let mut refused = 0;
        for _ in 0..500 {
            match LaneAStore::open(dir.path()) {
                Ok((store, _)) => drop(store),
                Err(StoreError::Locked) => refused += 1,
                Err(e) => panic!("{e}"),
            }
        }
        stop.store(true, Ordering::SeqCst);
        let ran = spawner.join().unwrap();
        assert!(ran > 0, "no child was spawned during the reopens");
        assert_eq!(refused, 0);
    }

    /// A store another holder keeps open is still refused, after Store::open's wait.
    #[test]
    fn a_held_store_is_still_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (_held, _) = LaneAStore::open(dir.path()).unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(
            LaneAStore::open(dir.path()),
            Err(StoreError::Locked)
        ));
        assert!(started.elapsed() >= goat2_thread_store::LOCK_WAIT);
    }

    struct CountingStore {
        inner: LaneAStore,
        page_sized_calls: std::sync::atomic::AtomicUsize,
    }

    impl ThreadStore for CountingStore {
        fn index_epoch(&self) -> Epoch {
            self.inner.index_epoch()
        }
        fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
            self.inner.create(id, created)
        }
        fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<Fold> {
            self.inner.fold(id)
        }
        fn cards(&self) -> Vec<ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&CardCursor>,
        ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
            self.inner.thread_epoch(id)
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
        ) -> StoreResult<(Vec<(LogLine, usize)>, bool, Option<u64>)> {
            self.page_sized_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> StoreResult<()> {
            self.inner.flush()
        }
    }

    #[test]
    fn read_after_and_read_after_bounded_preserve_order_and_stop_early() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let (inner, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
        let store = CountingStore {
            inner,
            page_sized_calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let id = ThreadId::new("big");
        store
            .create(
                &id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "big".into(),
                    project_id: None,
                    bot_id: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    parent: None,
                    launched_by: None,
                    engine: EngineConfig {
                        additional_workspace_roots: None,
                        interaction_mode: None,
                        provider_instance_id: "codex".into(),
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "m".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::FullAccess,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        // Append 1,200 lines (> 2 pages of 512) to test multi-page O(N) read_after and early stop.
        for batch in 0..12 {
            let events: Vec<LogEvent> = (0..100)
                .map(|k| {
                    let n = batch * 100 + k;
                    LogEvent::InputAccepted(InputAccepted {
                        context_records: Vec::new(),
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        input_id: format!("in_{n}").into(),
                        from: InputSource::User,
                        kind: None,
                        source: None,
                        request_hash: None,
                        mode: InputMode::Followup,
                        text: format!("msg {n}: {}", "a".repeat(200)),
                        attachments: vec![],
                        client_request_id: format!("cr_{n}"),
                        starts_run: false,
                        model_override: None,
                    })
                })
                .collect();
            store.append(&id, events).unwrap();
        }
        let head = store.last_seq(&id).unwrap();
        assert_eq!(head, 1201);

        // Full read_after preserves exact oldest-first order across 3 pages.
        let all = store.read_after(&id, 0).unwrap();
        let seqs: Vec<u64> = all.iter().map(|l| l.seq).collect();
        assert_eq!(seqs, (1..=head).collect::<Vec<_>>());

        // Edge case: missing thread.
        assert!(matches!(
            store.read_after_bounded(&ThreadId::new("missing"), 0, 128, 1024 * 1024),
            Err(StoreError::ThreadMissing(_))
        ));

        // Edge case: after >= head -> empty, 0 page reads.
        store.page_sized_calls.store(0, Ordering::SeqCst);
        let empty = store
            .read_after_bounded(&id, head, 128, 1024 * 1024)
            .unwrap();
        assert!(matches!(empty, ReadAfterBounded::Lines(ref l) if l.is_empty()));
        assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 0);

        // Within bounds (last 50 lines): returns exact lines matching read_after.
        store.page_sized_calls.store(0, Ordering::SeqCst);
        let tail = store
            .read_after_bounded(&id, head - 50, 128, 1024 * 1024)
            .unwrap();
        let ReadAfterBounded::Lines(lines) = tail else {
            panic!("expected Lines within bound");
        };
        assert_eq!(
            lines.iter().map(|l| l.seq).collect::<Vec<_>>(),
            ((head - 49)..=head).collect::<Vec<_>>()
        );
        assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 1);

        // Exceeds max_events (128) on a 1,201-line thread: stops after 1 page read!
        store.page_sized_calls.store(0, Ordering::SeqCst);
        let over_events = store.read_after_bounded(&id, 1, 128, 1024 * 1024).unwrap();
        assert!(matches!(over_events, ReadAfterBounded::Exceeded));
        assert_eq!(
            store.page_sized_calls.load(Ordering::SeqCst),
            1,
            "must stop on first page without scanning older pages"
        );

        // Exceeds max_bytes (10 KiB) with fewer than 128 events: stops after 1 page read!
        store.page_sized_calls.store(0, Ordering::SeqCst);
        let over_bytes = store
            .read_after_bounded(&id, head - 100, 128, 10 * 1024)
            .unwrap();
        assert!(matches!(over_bytes, ReadAfterBounded::Exceeded));
        assert_eq!(store.page_sized_calls.load(Ordering::SeqCst), 1);
    }
}
