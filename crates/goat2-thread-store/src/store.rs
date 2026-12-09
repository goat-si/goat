//! The store: thread folders, card index, reads and startup.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Instant;

use serde::Serialize;

use crate::blob;
use crate::contract::*;
use crate::error::{Result, StoreError};
use crate::fold;
use crate::fsutil::{
    atomic_write, new_uuid, now_rfc3339, random_hex, sync_dir, validate_new_thread_id,
    validate_thread_id,
};
use crate::index::{self, INDEX_FILE, Index, RebuildReason};
use crate::line::{self, Parsed};
use crate::log::{self, LOG_FILE, PendingRepair, Repair, Tail, TailError};
use crate::segment;
use crate::syncgroup::SyncGroup;

mod compact;
mod create;
mod file_identity;
mod gate_delete;
mod read;
mod recovery;
mod recovery_append;
mod rows;
mod write;

pub use file_identity::*;

const THREADS_DIR: &str = "threads";
const CARD_FILE: &str = "card.json";
const LOCK_FILE: &str = "store.lock";
const RESTORE_INTENT_PREFIX: &str = ".restore-intent-";
const RESTORE_STAGING_PREFIX: &str = ".restore-staging-";
/// How long `Store::open` waits for a held `store.lock` before it reports `Locked`.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(10);
const SUB_CAPACITY: usize = 1024;
const PAGE_MAX: u32 = 512;
const HINT_EVERY: u64 = 64;
const MAX_RECOVERY_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Upper bound on total decompressed bytes read from the boundary `.jsonl.zst` segment during
/// bounded `recovery_range` scans (2x the default 64 MiB `compact_bytes` threshold) so
/// crafted/zstd-bomb segments fail closed.
const MAX_SEGMENT_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;

/// Per-segment total decompressed byte cap for normal history reads, scaled by the segment's
/// declared record count (`last - first + 1`) so legitimate large compacted segments are never
/// falsely rejected while crafted segments cannot decompress unbounded bytes per declared record.
fn segment_read_decompressed_cap(first: u64, last: u64) -> Option<usize> {
    let max_records = last.saturating_sub(first).saturating_add(1);
    usize::try_from(max_records.saturating_mul(MAX_RECOVERY_LINE_BYTES as u64)).ok()
}

/// The callback [Store::set_flush_waker] registers.
pub type FlushWaker = Arc<dyn Fn() + Send + Sync>;

/// Store settings.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// Sync files, directories and index commits at the points DESIGN.md names. Turn off only for
    /// generated fixtures.
    pub fsync: bool,
    /// Compact a thread's `goat.jsonl` once it holds more than this many bytes of lines: at the
    /// next checkpoint after `run.finished`, the lines before it move into a sealed zstd segment
    /// (see `segment.rs`). 64 MiB by default; tests lower it.
    pub compact_bytes: u64,
    /// At most this many thread logs keep an append handle open; the least recently appended is
    /// closed and reopened (and checked against what the store wrote) on its next append. 128 by
    /// default, so the store stays well under a 256 open-file limit.
    pub max_open_logs: usize,
    /// Injected failures for crash and I/O tests. Not for production use.
    #[doc(hidden)]
    pub faults: Faults,
}

impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            fsync: true,
            compact_bytes: 64 * 1024 * 1024,
            max_open_logs: 128,
            faults: Faults::default(),
        }
    }
}

/// Test-only fault switches (see `testing::set_faults`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Faults {
    /// Opening or probing a thread's log or folder fails with an I/O error.
    pub fail_log_reads: bool,
    /// Syncing a thread's log fails with an I/O error.
    pub fail_log_syncs: bool,
    /// An index rebuild stops (returns an error) before it writes its rows.
    pub stop_rebuild_before_rows: bool,
    /// Writing card.json fails with an I/O error.
    pub fail_cache_writes: bool,
    /// `delete_thread`: syncing the threads directory after the rename fails.
    pub fail_delete_dir_sync: bool,
    /// `delete_thread`: removing the index row after the rename fails.
    pub fail_delete_index: bool,
    /// Compaction stops after the segment is renamed into place, before `goat.jsonl` is swapped
    /// (as a crash there would).
    pub stop_compaction_before_swap: bool,
    /// Reading the identity of an open `goat.jsonl` handle fails (as on a volume without stable
    /// file ids, or a failed lookup).
    pub fail_file_id: bool,
    /// The data folder's volume is classified as unsupported ("an exFAT volume"), as on a Windows
    /// FAT/exFAT drive or network share: no identity is trusted.
    pub fake_unsupported_volume: bool,
    /// `create_thread`'s cleanup after an identity refusal cannot remove the empty log (as when
    /// another process holds it open).
    pub fail_create_cleanup: bool,
}

fn injected(what: &str) -> std::io::Error {
    std::io::Error::other(format!("injected fault: {what}"))
}

/// What `Store::open` did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupReport {
    pub threads: usize,
    pub index: IndexOutcome,
    /// `goat.jsonl` files opened during startup. 0 for a clean start.
    pub logs_opened: u64,
    pub refolded: Vec<String>,
    pub settled: Vec<Settled>,
    pub repaired: Vec<Repaired>,
    pub abandoned_creates: Vec<String>,
    pub removed_deleted: Vec<String>,
    pub corrupt: Vec<Problem>,
    pub unsupported: Vec<Problem>,
    /// Folders an index rebuild could not index (the index stays incomplete).
    pub unindexed: Vec<Problem>,
    /// Set when the data folder is on a volume whose file ids the store cannot trust (Windows: not a
    /// local NTFS or ReFS drive): the store opened read-only, repaired and settled nothing, and
    /// refuses every thread write with this message.
    pub read_only: Option<String>,
    /// What a read-only open (or a write gate refusal at startup) left as it found it: a torn tail,
    /// an interrupted compaction, a run or start that was not settled, an unfinished create,
    /// delete or restore. The next writable open handles them.
    pub untouched: Vec<Problem>,
    pub timings: StartupTimings,
}

impl StartupReport {
    fn empty() -> Self {
        StartupReport {
            threads: 0,
            index: IndexOutcome::Loaded,
            logs_opened: 0,
            refolded: Vec::new(),
            settled: Vec::new(),
            repaired: Vec::new(),
            abandoned_creates: Vec::new(),
            removed_deleted: Vec::new(),
            corrupt: Vec::new(),
            unsupported: Vec::new(),
            unindexed: Vec::new(),
            read_only: None,
            untouched: Vec::new(),
            timings: StartupTimings::default(),
        }
    }

    fn leave(&mut self, id: &ThreadId, detail: impl Into<String>) {
        self.untouched.push(Problem {
            thread_id: id.to_string(),
            detail: detail.into(),
        });
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum IndexOutcome {
    Loaded,
    Rebuilt { reason: String, complete: bool },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settled {
    pub thread_id: String,
    pub run_id: String,
    pub outcome: RunOutcome,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repaired {
    pub thread_id: String,
    pub repair: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub thread_id: String,
    pub detail: String,
}

/// Milliseconds per startup phase.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupTimings {
    pub lock_ms: f64,
    pub index_open_ms: f64,
    pub load_ms: f64,
    pub rebuild_ms: f64,
    pub recover_ms: f64,
    pub settle_ms: f64,
    pub total_ms: f64,
}

/// Result of `append`.
#[derive(Debug, Clone)]
pub struct Appended {
    pub lines: Vec<LogLine>,
    pub card: ThreadCard,
    /// The fold after these lines.
    pub fold: Fold,
}

/// State a reader starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The log seq this state includes.
    pub seq: u64,
    pub card: ThreadCard,
    pub fold: Fold,
    /// True when taken from a checkpoint line, false when built from the current state.
    pub from_checkpoint: bool,
}

/// Result of `read`.
#[derive(Debug, Clone)]
pub struct ThreadRead {
    pub reset: Option<ResetReason>,
    pub snapshot: Option<Snapshot>,
    /// Contiguous lines ending at the head, after the snapshot (or the cursor).
    pub lines: Vec<LogLine>,
    /// `(epoch, head)`; absent when the thread is missing.
    pub cursor: Option<ThreadCursor>,
}

/// Result of `read_page`: oldest first.
#[derive(Debug, Clone)]
pub struct Page {
    pub lines: Vec<LogLine>,
    pub has_more: bool,
    /// Seq of the oldest line this page scanned, including lines this build skips (unknown
    /// event types are not in `lines`). Page on with `before = first_seq`: a page of only skipped
    /// lines has no `lines` but still moves the cursor. `None` when nothing was scanned.
    pub first_seq: Option<u64>,
}

/// Result of `read_page_sized`: oldest first, carrying each line's raw JSONL byte size.
#[derive(Debug, Clone)]
pub struct SizedPage {
    pub lines: Vec<LogLine>,
    /// Raw JSONL byte size (including trailing newline, `raw.len() + 1`) for each line in `lines`.
    pub line_bytes: Vec<usize>,
    pub has_more: bool,
    /// Seq of the oldest line this page scanned, including lines this build skips (unknown
    /// event types are not in `lines`). Page on with `before = first_seq`: a page of only skipped
    /// lines has no `lines` but still moves the cursor. `None` when nothing was scanned.
    pub first_seq: Option<u64>,
}

/// Result of `cards_after`.
#[derive(Debug, Clone)]
pub struct CardsRead {
    pub reset: Option<ResetReason>,
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
}

/// Live card subscription message.
#[derive(Debug, Clone)]
pub enum CardUpdate {
    Changed(Box<ThreadCard>),
    Removed { thread_id: ThreadId, card_seq: u64 },
}

/// Live thread subscription message: lines appended after the replay.
#[derive(Debug, Clone)]
pub struct ThreadUpdate {
    pub lines: Vec<LogLine>,
}

/// Card lookup by index fields. Unset fields match everything.
#[derive(Debug, Clone, Default)]
pub struct CardFilter {
    pub cwd: Option<String>,
    pub parent_thread_id: Option<ThreadId>,
    pub status: Option<ThreadStatus>,
    pub kind: Option<ThreadKind>,
    pub bot_id: Option<BotId>,
    pub project_id: Option<ProjectId>,
    pub archived: Option<bool>,
}

impl CardFilter {
    fn matches(&self, card: &ThreadCard) -> bool {
        self.cwd.as_ref().is_none_or(|c| &card.engine.cwd == c)
            && self
                .parent_thread_id
                .as_ref()
                .is_none_or(|p| card.parent.as_ref().is_some_and(|x| &x.thread_id == p))
            && self.status.as_ref().is_none_or(|s| &card.status == s)
            && self.kind.as_ref().is_none_or(|k| &card.kind == k)
            && self
                .bot_id
                .as_ref()
                .is_none_or(|b| card.bot_id.as_ref() == Some(b))
            && self
                .project_id
                .as_ref()
                .is_none_or(|p| card.project_id.as_ref() == Some(p))
            && self
                .archived
                .is_none_or(|a| card.archived_at.is_some() == a)
    }
}

#[derive(Debug, Clone)]
enum Health {
    /// Loaded from the index; the log tail has not been checked in this process.
    Unverified,
    Ready,
    Unsupported {
        seq: u64,
        v: u64,
        kind: String,
    },
    Corrupt(String),
    Poisoned(String),
    /// Deleted while another caller waited for this thread's lock; the id may already belong to a
    /// new thread with its own slot.
    Deleted,
}

struct Slot {
    id: ThreadId,
    dir: PathBuf,
    card: ThreadCard,
    fold: Fold,
    health: Health,
    header_end: u64,
    len: u64,
    synced_len: u64,
    /// Identity of this slot's append handle in [Store::writers]: a unique slot key and a
    /// generation bumped whenever the handle must not be used again (a failed write, quarantine,
    /// the compaction swap, delete). A stale handle is simply never looked up and ages out.
    log_key: u64,
    log_gen: u64,
    /// Device and inode of the hot file the last append handle was opened on (unix), so a handle
    /// reopened after eviction cannot silently append to a file swapped in outside the store.
    /// On Windows: volume serial number and file id of the open handle (see [file_id]).
    log_file_id: Option<FileId>,
    /// The index row's dirty mark is durably 1.
    durable_dirty: bool,
    /// card.json / index row lag the in-memory card.
    stale: bool,
    /// Last failed card.json / index write, if the cache is behind because of it.
    cache_error: Option<String>,
    /// seq -> line start offset, every [HINT_EVERY] lines seen.
    hints: BTreeMap<u64, u64>,
    /// (seq, start offset) of the last checkpoint line this process wrote: a compaction point.
    last_checkpoint: Option<(u64, u64)>,
    /// Bytes of the checkpoint lines this process appended to the hot file since it opened or
    /// last compacted it. Each copies the whole card and fold and only the newest is current, so
    /// with a large fold (native agent history) they can make up most of the hot file.
    hot_checkpoint_bytes: u64,
    /// A compaction of this thread is running (its compression happens without the thread lock).
    compacting: bool,
    /// The fold's native agent history (C5-8) is in memory. The index doc leaves it out to keep
    /// startup small, so a slot loaded from an index row restores it from card.json (or a replay)
    /// before it folds a line or writes its cache.
    native_loaded: bool,
    subs: Vec<SyncSender<ThreadUpdate>>,
}

impl Slot {
    fn log_path(&self) -> PathBuf {
        self.dir.join(LOG_FILE)
    }

    fn check_health(&self) -> Result<()> {
        match &self.health {
            Health::Ready | Health::Unverified => Ok(()),
            Health::Unsupported { seq, v, kind } => Err(StoreError::UnsupportedEvent {
                thread: self.id.to_string(),
                seq: *seq,
                kind: kind.clone(),
                v: *v,
            }),
            Health::Corrupt(detail) => Err(StoreError::CorruptLog {
                thread: self.id.to_string(),
                detail: detail.clone(),
            }),
            Health::Poisoned(detail) => Err(StoreError::Poisoned {
                thread: self.id.to_string(),
                detail: detail.clone(),
            }),
            Health::Deleted => Err(StoreError::ThreadMissing(self.id.to_string())),
        }
    }

    fn is_deleted(&self) -> bool {
        matches!(self.health, Health::Deleted)
    }
}

/// A hot file past this size whose lines are more than half checkpoint copies is compacted before
/// it reaches [StoreOptions::compact_bytes] (P0-02.4).
const CHECKPOINT_HEAVY_MIN_BYTES: u64 = 4 * 1024 * 1024;

/// Whether a hot file holding `lines` bytes after its header, `checkpoints` of them checkpoint
/// lines this process wrote, is due for compaction.
fn compaction_due(lines: u64, checkpoints: u64, compact_bytes: u64) -> bool {
    lines > compact_bytes
        || (lines > CHECKPOINT_HEAVY_MIN_BYTES && checkpoints.saturating_mul(2) > lines)
}

/// A compaction decided under the thread lock: the hot file's lines before `cut` (the checkpoint
/// line with seq `cut_seq`) move into a segment.
struct CompactionPlan {
    dir: PathBuf,
    header_end: u64,
    cut: u64,
    cut_seq: u64,
    /// [Slot::hot_checkpoint_bytes] when the plan was made: the copies the swap moves out. Lines
    /// appended while the segment is written stay in the hot file and stay counted.
    checkpoint_bytes: u64,
    /// The hot log's identity when the plan was made (the write gate's H): the compaction reads
    /// only a handle with this identity, and the swap happens only while the slot still has it.
    log_id: FileId,
}

struct Shared {
    index: Index,
    epoch: Epoch,
    next_card_seq: u64,
    cards: HashMap<ThreadId, ThreadCard>,
    /// cardSeq of the latest deletion in this process (0: none). A cursor before it is reset.
    last_deletion_seq: u64,
    subs: Vec<SyncSender<CardUpdate>>,
    /// Per thread, what its parent's child counts need (card + fold facts). Memory only: rebuilt
    /// from the index docs at open, updated whenever a card is put.
    summaries: HashMap<ThreadId, ChildSummary>,
    /// parent -> its local children.
    kids: HashMap<ThreadId, HashSet<ThreadId>>,
    /// While `open` loads the cards: parents' counts are updated in place, without a new cardSeq.
    loading: bool,
}

/// What a parent's `ChildCounts` need from one thread (contract doc on ChildCounts, lane C C5-6).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildSummary {
    parent: Option<ThreadId>,
    active: bool,
    queued: bool,
    needs_you: bool,
    archived: bool,
    last: Option<RunOutcome>,
}

impl ChildSummary {
    fn of(card: &ThreadCard, fold: &Fold) -> Self {
        Self {
            parent: card.parent.as_ref().map(|p| p.thread_id.clone()),
            active: fold.active_run_id.is_some(),
            queued: !fold.queued_inputs.is_empty(),
            needs_you: card.open_asks + card.open_resends.unwrap_or(0) > 0,
            archived: card.archived_at.is_some(),
            last: fold.last_run_outcome.clone(),
        }
    }
}

impl Shared {
    fn publish(&mut self, card: &mut ThreadCard) {
        self.assign_seq(card);
        self.announce(card);
    }

    /// The child counts of `parent`, from its local children's summaries.
    fn counts_for(&self, parent: &ThreadId) -> ChildCounts {
        let mut c = ChildCounts::default();
        for id in self.kids.get(parent).into_iter().flatten() {
            let Some(s) = self.summaries.get(id) else {
                continue;
            };
            c.total += 1;
            if s.active && !s.archived {
                c.running += 1;
            }
            if s.needs_you && !s.archived {
                c.needs_you += 1;
            }
            if !s.active && !s.queued && s.last == Some(RunOutcome::Completed) {
                c.done += 1;
            }
            if !s.active && s.last == Some(RunOutcome::Failed) {
                c.failed += 1;
            }
        }
        c
    }

    /// Put a thread's card in the card set: its own child counts are filled in, its summary is
    /// noted, and its parent's counts are refreshed. `publish` assigns a new cardSeq and tells
    /// card subscribers; otherwise the card replaces the held one quietly, never lowering its
    /// cardSeq.
    fn put(&mut self, card: &mut ThreadCard, fold: &Fold, publish: bool) {
        card.children = self.counts_for(&card.id);
        if publish {
            self.publish(card);
        } else {
            if let Some(held) = self.cards.get(&card.id) {
                card.card_seq = card.card_seq.max(held.card_seq);
            }
            self.cards.insert(card.id.clone(), card.clone());
        }
        let summary = ChildSummary::of(card, fold);
        let old = self.summaries.insert(card.id.clone(), summary.clone());
        if old.as_ref() == Some(&summary) {
            return;
        }
        let old_parent = old.and_then(|s| s.parent);
        if old_parent != summary.parent
            && let Some(p) = &old_parent
        {
            if let Some(set) = self.kids.get_mut(p) {
                set.remove(&card.id);
            }
            self.refresh_parent(p);
        }
        if let Some(p) = &summary.parent {
            self.kids
                .entry(p.clone())
                .or_default()
                .insert(card.id.clone());
            self.refresh_parent(p);
        }
    }

    /// A thread left the store: drop it from its parent's counts.
    fn forget(&mut self, id: &ThreadId) {
        self.cards.remove(id);
        if let Some(parent) = self.summaries.remove(id).and_then(|s| s.parent) {
            if let Some(set) = self.kids.get_mut(&parent) {
                set.remove(id);
            }
            self.refresh_parent(&parent);
        }
    }

    /// Recompute a parent's counts; republish its card at a new cardSeq only when they changed.
    fn refresh_parent(&mut self, parent: &ThreadId) {
        let counts = self.counts_for(parent);
        let Some(held) = self.cards.get(parent) else {
            return;
        };
        if held.children == counts {
            return;
        }
        let mut card = held.clone();
        card.children = counts;
        if self.loading {
            self.cards.insert(parent.clone(), card);
        } else {
            self.publish(&mut card);
        }
    }

    fn assign_seq(&mut self, card: &mut ThreadCard) {
        card.card_seq = self.next_card_seq;
        self.next_card_seq += 1;
    }

    /// Put the card in the card set and tell card subscribers.
    fn announce(&mut self, card: &ThreadCard) {
        self.cards.insert(card.id.clone(), card.clone());
        let update = CardUpdate::Changed(Box::new(card.clone()));
        self.subs.retain(|tx| {
            !matches!(
                tx.try_send(update.clone()),
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_))
            )
        });
    }

    fn max_card_seq(&self) -> u64 {
        self.next_card_seq - 1
    }
}

/// The per-thread folder store. See DESIGN.md.
pub struct Store {
    root: PathBuf,
    opts: StoreOptions,
    /// The data folder's volume problem found by `open`: the store is read-only for its lifetime.
    read_only: Option<VolumeProblem>,
    /// What the store left as it found it after `open` returned: a first touch (or a write that
    /// checked a thread first) that found a repair it may not make (review R1). [StartupReport]
    /// holds what `open` itself left; [Store::untouched] answers both.
    later_untouched: Mutex<Vec<Problem>>,
    slots: RwLock<HashMap<ThreadId, Arc<Mutex<Slot>>>>,
    shared: Mutex<Shared>,
    crashed: std::sync::atomic::AtomicBool,
    logs_opened: std::sync::atomic::AtomicU64,
    faults: Mutex<Faults>,
    index_complete: std::sync::atomic::AtomicBool,
    /// Test hook: `create_thread` waits on both barriers right before it announces the card.
    create_pause: Mutex<Option<(Arc<std::sync::Barrier>, Arc<std::sync::Barrier>)>>,
    /// Test hook: `delete_thread` waits on barriers 0,1 after taking the thread lock and on 2,3
    /// after removing the thread from the map, still holding the lock.
    delete_pause: Mutex<Option<[Arc<std::sync::Barrier>; 4]>>,
    /// Ids with a `create_thread` in progress. A second create of the same id waits for the first
    /// to finish, then sees the thread (ThreadExists) or, if the first failed, creates it itself.
    creating: Mutex<HashSet<ThreadId>>,
    creating_done: std::sync::Condvar,
    /// Test hook: a compaction waits on both barriers right before it writes its segment.
    compact_pause: Mutex<Option<(Arc<std::sync::Barrier>, Arc<std::sync::Barrier>)>>,
    /// Log syncs share drive cache flushes across threads (Apple group commit).
    sync_group: SyncGroup,
    /// Open append handles, at most [StoreOptions::max_open_logs] (least recently used closed).
    writers: Mutex<crate::writers::Writers>,
    /// Called when something waits for [Store::flush] ([Store::set_flush_waker]).
    flush_waker: Mutex<Option<FlushWaker>>,
    /// Declared last so it drops last: the lock is released only after every log file and the
    /// index connection above have closed.
    /// None only for a read-only store whose data folder has no lock file (it creates none).
    _lock: Option<StoreLock>,
}

/// The held `store.lock`. Dropping it unlocks explicitly before the file closes: a child spawned
/// by any thread of this process shares the open lock file from fork until exec, and only an
/// explicit unlock releases the lock while such a copy is still open.
struct StoreLock(File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

const REPLACED_OUTSIDE: &str = "goat.jsonl is shorter than the store wrote or is not the file it \
     wrote: replaced or truncated outside the store";

/// Start of the refusal for an append handle whose identity could not be read (the full detail
/// adds [Store::identity_hint]): the store cannot prove it is the file it wrote, so nothing is appended.
/// Not a quarantine: the next append tries again.
const LOG_IDENTITY_UNAVAILABLE: &str = "the identity of goat.jsonl could not be read, so the \
     store cannot prove it is the file it wrote; nothing was appended";

/// A read of the hot file that runs past its end: the store wrote more than the file now holds,
/// so goat.jsonl was replaced or truncated outside the store (its append handle still points at
/// the old file). Reported as CorruptLog, not a bare I/O error that looks retryable.
fn replaced_outside(id: &ThreadId, e: StoreError) -> StoreError {
    match e {
        StoreError::Io(io) if io.kind() == std::io::ErrorKind::UnexpectedEof => {
            StoreError::CorruptLog {
                thread: id.to_string(),
                detail: REPLACED_OUTSIDE.into(),
            }
        }
        other => other,
    }
}

/// After a read found the log replaced outside the store, stop appending to the thread: its
/// append handle points at the removed file, so anything written there would be lost at the next
/// start. The thread stays corrupt until the store is reopened and checks the file as it is.
fn quarantine(slot: &mut Slot, e: StoreError) -> StoreError {
    if let StoreError::CorruptLog { detail, .. } = &e
        && detail == REPLACED_OUTSIDE
        && matches!(slot.health, Health::Ready | Health::Unsupported { .. })
    {
        slot.health = Health::Corrupt(REPLACED_OUTSIDE.into());
        slot.log_gen += 1;
        // Live readers disconnect; a resubscribe gets the CorruptLog.
        slot.subs.clear();
    }
    e
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// True when an item is done: a terminal status and no body still marked `streaming`.
fn item_is_finished(item: &TurnItem) -> bool {
    let streaming = match &item.body {
        TurnItemBody::AssistantMessage { streaming, .. }
        | TurnItemBody::Reasoning { streaming, .. }
        | TurnItemBody::ProposedPlan { streaming, .. } => *streaming,
        _ => false,
    };
    // An approval or question card is final content while it waits for a person: its open or
    // answered state lives in request.opened / request.resolved, not in the item's status.
    let request_card = matches!(
        item.body,
        TurnItemBody::ApprovalRequest { .. } | TurnItemBody::UserInputRequest { .. }
    );
    if request_card && item.status == TurnItemStatus::Waiting {
        return true;
    }
    !streaming
        && !matches!(
            item.status,
            TurnItemStatus::Idle
                | TurnItemStatus::Pending
                | TurnItemStatus::Running
                | TurnItemStatus::Waiting
        )
}

/// Holds one id in `Store::creating`; dropping it releases the id and wakes waiting creates.
struct CreateReservation<'a> {
    store: &'a Store,
    id: ThreadId,
}

impl Drop for CreateReservation<'_> {
    fn drop(&mut self) {
        lock(&self.store.creating).remove(&self.id);
        self.store.creating_done.notify_all();
    }
}

fn tail_problem(err: TailError) -> std::result::Result<String, StoreError> {
    match err {
        TailError::Io(e) => Err(e.into()),
        TailError::Missing => Ok("goat.jsonl is missing".into()),
        TailError::BadHeader(d) => Ok(format!("header: {d}")),
        TailError::Corrupt(d) => Ok(d),
    }
}

fn tail_error(id: &ThreadId, err: TailError) -> StoreError {
    match tail_problem(err) {
        Ok(detail) => StoreError::CorruptLog {
            thread: id.to_string(),
            detail,
        },
        Err(io) => io,
    }
}

/// The volume problem of `dir` with the injected faults applied (an "unsupported volume" fault
/// classifies every folder as exFAT).
fn volume_problem_with(faults: &Faults, dir: &Path) -> Option<VolumeProblem> {
    if faults.fake_unsupported_volume {
        let kind = "an exFAT volume".to_string();
        return Some(VolumeProblem {
            message: volume_problem_message(&kind),
            kind,
        });
    }
    data_dir_volume_problem(dir)
}

/// A log tail verified through the write gate: the handle it was read on, the identity read there
/// (None when it could not be read, or on a read-only store) and the tail.
struct CheckedTail {
    file: File,
    identity: Option<FileId>,
    tail: Tail,
}

/// A folder replayed by [Store::replay_folder].
struct Replayed {
    card: ThreadCard,
    fold: Fold,
    health: Health,
    tail: Tail,
    /// The identity of the hot log the fold was read from (None when it could not be read).
    identity: Option<FileId>,
    /// What a read-only store left unrepaired.
    untouched: Option<String>,
}

/// True for the write gate's refusal (identity unavailable, read-only store): nothing was written
/// and the log is not known to be corrupt.
fn is_refusal(e: &StoreError) -> bool {
    matches!(e, StoreError::CorruptLog { detail, .. } if detail.starts_with(LOG_IDENTITY_UNAVAILABLE))
}

fn refusal_detail(e: &StoreError) -> String {
    match e {
        StoreError::CorruptLog { detail, .. } => detail.clone(),
        other => other.to_string(),
    }
}

fn pending_text(pending: &PendingRepair) -> String {
    match pending {
        PendingRepair::NewlineMissing => {
            "the missing newline after the last line was not added: the data folder is read-only"
                .into()
        }
        PendingRepair::IncompleteTail { bytes } => format!(
            "{bytes} incomplete bytes at the end of goat.jsonl were left in place: the data folder is read-only"
        ),
    }
}

fn repair_text(repair: &Repair) -> String {
    match repair {
        Repair::Truncated { bytes, saved_to } => {
            format!(
                "cut {bytes} incomplete bytes, saved to {}",
                saved_to.display()
            )
        }
        Repair::NewlineAdded => "added the missing newline after the last line".into(),
    }
}

fn strip_wire_only(card: &mut ThreadCard) {
    card.interaction_mode = None;
    card.machine = None;
    card.fenced = None;
    card.provider_wait = None;
    card.repository_key = None;
    card.woke_at = None;
    card.start_hold = None;
    card.run_stop = None;
    // Derived from the local children in memory (Shared::counts_for), never persisted.
    card.children = ChildCounts::default();
    // Projected by Host::serve_card from ForgeHost/pr_watch and actor runtime, never persisted.
    card.pull_requests = None;
    card.background_wake = false;
    card.can_promote_to_steer = None;
}

fn card_doc(card: &ThreadCard, fold: &Fold) -> Result<String> {
    let mut card = card.clone();
    strip_wire_only(&mut card);
    Ok(serde_json::to_string(&CardFile::new(card, fold.clone()))?)
}

/// The index row's doc: card.json without the fold's native agent history (C5-8: carried in
/// card.json and checkpoints, not the startup index; restored on first touch).
fn index_doc(card: &ThreadCard, fold: &Fold) -> Result<String> {
    let mut fold = fold.clone();
    fold.native_agents = Vec::new();
    fold.native_agents_truncated = 0;
    fold.native_agents_from = None;
    card_doc(card, &fold)
}

#[cfg(test)]
mod rc2_machine_tests {
    use super::*;

    #[test]
    fn card_document_strips_new_child_counts() {
        let mut file: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        file.card.children.needs_you = 2;
        file.card.children.failed = 3;
        file.card.children.done = 4;
        let doc = card_doc(&file.card, &file.fold).unwrap();
        let json: serde_json::Value = serde_json::from_str(&doc).unwrap();
        for key in ["needsYou", "failed", "done"] {
            assert!(json["card"]["children"].get(key).is_none());
        }
        let saved: CardFile = serde_json::from_str(&doc).unwrap();
        assert_eq!(
            (
                saved.card.children.needs_you,
                saved.card.children.failed,
                saved.card.children.done
            ),
            (0, 0, 0)
        );
    }

    #[test]
    fn card_document_does_not_persist_wire_machine() {
        let mut file: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        file.card.machine = Some(goat2_contracts::MachineRef {
            node_id: "remote".into(),
            name: "Remote".into(),
        });
        let doc = card_doc(&file.card, &file.fold).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("card.json");
        std::fs::write(&path, doc).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(value["card"].get("machine").is_none());
        assert_eq!(file.card.machine.unwrap().node_id, "remote");
    }

    #[test]
    fn card_document_strips_wire_only_pull_requests_and_background_wake() {
        let mut file: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        file.card.pull_requests = Some(vec![goat2_contracts::ThreadCardPullRequest {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
            url: "https://github.com/owner/repo/pull/7".into(),
            state: goat2_contracts::PullRequestState::Open,
            title: "Wire PR".into(),
            head_branch: "feat/wire".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: Some("2026-12-04T09:00:00Z".into()),
            merged_at: None,
            closed_at: None,
            linked_at: Some("2026-12-04T08:00:00Z".into()),
            review_decision: None,
            checks_state: None,
            mergeability: None,
            watching: true,
            watch_holding: true,
            watch_started_at: Some("2026-12-04T08:30:00Z".into()),
        }]);
        file.card.background_wake = true;
        file.card.can_promote_to_steer = Some(true);
        for doc in [
            card_doc(&file.card, &file.fold).unwrap(),
            index_doc(&file.card, &file.fold).unwrap(),
        ] {
            let value: serde_json::Value = serde_json::from_str(&doc).unwrap();
            assert!(
                value["card"].get("pullRequests").is_none(),
                "wire-only pullRequests must not be persisted: {doc}"
            );
            assert!(
                value["card"].get("backgroundWake").is_none(),
                "wire-only backgroundWake must not be persisted: {doc}"
            );
            assert!(
                value["card"].get("canPromoteToSteer").is_none(),
                "wire-only steer state must not be persisted: {doc}"
            );
        }
    }

    #[test]
    fn restart_holds_accepted_and_pending_steers_once() {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::new("restart-steers");
        let run = RunId::new("run");
        let cached: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        let created = ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: cached.card.engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        };
        let input = |id: &str| {
            LogEvent::InputAccepted(InputAccepted {
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: InputId::new(id),
                from: InputSource::User,
                mode: InputMode::Steer,
                text: id.into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: id.into(),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
            })
        };
        let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        store.create_thread(Some(id.clone()), created).unwrap();
        store
            .append(
                &id,
                vec![
                    input("turn"),
                    LogEvent::RunStarted(RunStarted {
                        run_id: run.clone(),
                        input_ids: vec![InputId::new("turn")],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::InputDelivered(InputDelivered {
                        input_id: InputId::new("turn"),
                        run_id: run.clone(),
                        delivered_as: DeliveredAs::Turn,
                        outcome: DeliveryOutcome::Accepted,
                    }),
                    input("accepted"),
                    input("pending"),
                    LogEvent::InputSteering(InputSteering {
                        input_id: InputId::new("accepted"),
                        run_id: run.clone(),
                    }),
                    LogEvent::InputDelivered(InputDelivered {
                        input_id: InputId::new("accepted"),
                        run_id: run.clone(),
                        delivered_as: DeliveredAs::Steer,
                        outcome: DeliveryOutcome::Accepted,
                    }),
                    LogEvent::InputSteering(InputSteering {
                        input_id: InputId::new("pending"),
                        run_id: run.clone(),
                    }),
                ],
            )
            .unwrap();
        testing::crash(store);
        let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert_eq!(report.settled.len(), 1);
        let fold = store.fold(&id).unwrap().unwrap();
        assert!(fold.queued_inputs.is_empty());
        assert_eq!(fold.held_inputs.len(), 1);
        assert_eq!(
            fold.held_inputs[0]
                .inputs
                .iter()
                .map(|q| q.input_id.as_str())
                .collect::<Vec<_>>(),
            vec!["accepted", "pending"]
        );
        drop(store);
        let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert!(report.settled.is_empty());
        assert_eq!(store.fold(&id).unwrap().unwrap(), fold);
    }

    #[test]
    fn restart_with_twenty_read_steers_one_unread_and_one_pending_resends_only_unread_and_pending()
    {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::new("restart-read-vs-unread-steers");
        let run = RunId::new("run");
        let cached: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        let created = ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: cached.card.engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        };
        let input = |id: &str| {
            LogEvent::InputAccepted(InputAccepted {
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: InputId::new(id),
                from: InputSource::User,
                mode: InputMode::Steer,
                text: id.into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: id.into(),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
            })
        };
        let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        store.create_thread(Some(id.clone()), created).unwrap();
        let mut events = vec![
            input("turn"),
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                input_ids: vec![InputId::new("turn")],
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::InputDelivered(InputDelivered {
                input_id: InputId::new("turn"),
                run_id: run.clone(),
                delivered_as: DeliveredAs::Turn,
                outcome: DeliveryOutcome::Accepted,
            }),
        ];
        for idx in 0..20 {
            let sid = format!("read-{idx}");
            events.push(input(&sid));
            events.push(LogEvent::InputSteering(InputSteering {
                input_id: InputId::new(&sid),
                run_id: run.clone(),
            }));
            events.push(LogEvent::InputDelivered(InputDelivered {
                input_id: InputId::new(&sid),
                run_id: run.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome: DeliveryOutcome::Accepted,
            }));
            events.push(LogEvent::InputSteerRead(InputSteerRead {
                input_id: InputId::new(&sid),
                run_id: run.clone(),
            }));
        }
        // One accepted steer the engine has NOT read yet + one in-flight pending steer.
        events.push(input("unread-steer"));
        events.push(LogEvent::InputSteering(InputSteering {
            input_id: InputId::new("unread-steer"),
            run_id: run.clone(),
        }));
        events.push(LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new("unread-steer"),
            run_id: run.clone(),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::Accepted,
        }));
        events.push(input("pending-only"));
        events.push(LogEvent::InputSteering(InputSteering {
            input_id: InputId::new("pending-only"),
            run_id: run.clone(),
        }));
        store.append(&id, events).unwrap();
        testing::crash(store);

        let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert_eq!(report.settled.len(), 1);
        let fold = store.fold(&id).unwrap().unwrap();
        assert!(fold.steered_inputs.is_empty());
        assert!(fold.pending_steers.is_empty());
        assert_eq!(fold.held_inputs.len(), 1);
        assert_eq!(
            fold.held_inputs[0]
                .inputs
                .iter()
                .map(|q| q.input_id.as_str())
                .collect::<Vec<_>>(),
            vec!["unread-steer", "pending-only"]
        );

        let out = store
            .append(
                &id,
                vec![LogEvent::RequestResolved(RequestResolved {
                    request_id: RequestId::new("resend:run"),
                    outcome: RequestOutcome::Resend,
                    option_id: None,
                    text: None,
                    answers: None,
                })],
            )
            .unwrap();
        assert!(out.fold.held_inputs.is_empty());
        assert_eq!(
            out.fold
                .queued_inputs
                .iter()
                .map(|q| q.input_id.as_str())
                .collect::<Vec<_>>(),
            vec!["unread-steer", "pending-only"]
        );
    }
}

/// card.json of a folder: `Ok(None)` when it is missing or not a valid v1 card file (a cache miss);
/// other I/O errors propagate.
fn read_card_file(dir: &Path) -> Result<Option<CardFile>> {
    let bytes = match fs::read(dir.join(CARD_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(std::str::from_utf8(&bytes).ok().and_then(index::decode_doc))
}

impl Store {
    /// Register the callback the store makes whenever something waits for [Store::flush]: an
    /// append (a batched card, an index row), a cache write to retry, or a thread still stale or
    /// poisoned after a flush. It is called once at registration, so whatever `open` left is
    /// flushed too. A host can then sleep between flushes instead of polling (P4-B, 0 Hz idle).
    pub fn set_flush_waker(&self, waker: FlushWaker) {
        *lock(&self.flush_waker) = Some(waker);
        self.want_flush();
    }

    /// Tell the registered flusher there is something to flush (no-op without one).
    pub(crate) fn want_flush(&self) {
        let waker = lock(&self.flush_waker).clone();
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Whether a store holds `root`'s lock right now, for a caller that waits without blocking
    /// its thread (an async runtime) before [Store::open], which keeps its own wait and stays the
    /// authority. A probe: a free lock is taken for a moment and let go at once, a held one is
    /// left alone; false while there is no lock file yet.
    pub fn lock_held(root: impl AsRef<Path>) -> Result<bool> {
        let file = match fs::File::open(root.as_ref().join(LOCK_FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                Ok(false)
            }
            Err(fs::TryLockError::WouldBlock) => Ok(true),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// Open (or create) a store at `root`. Takes an exclusive lock, loads the card index (or
    /// rebuilds it from the folders), recovers dirty / active threads and settles runs that were
    /// active when the previous process ended.
    pub fn open(root: impl AsRef<Path>, opts: StoreOptions) -> Result<(Store, StartupReport)> {
        let t_total = Instant::now();
        let root = root.as_ref().to_path_buf();
        let mut timings = StartupTimings::default();
        let t = Instant::now();
        // Coordinator decision 1 (goat2_win_store_write_gate), checked before anything else: on a
        // volume whose file ids cannot be trusted the store opens read-only and writes nothing at
        // all in the data folder (no threads/, no lock file, no index change), and refuses every
        // thread write with the move hint.
        let read_only = volume_problem_with(&opts.faults, &root);
        let lock_path = root.join(LOCK_FILE);
        let lock_file = if read_only.is_none() {
            fs::create_dir_all(root.join(THREADS_DIR))?;
            Some(
                fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&lock_path)?,
            )
        } else {
            // An existing lock file is locked through a read-only handle; none is created.
            match fs::File::open(&lock_path) {
                Ok(file) => Some(file),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            }
        };
        // A lock that goes away within LOCK_WAIT is not a second holder. A child spawned by any
        // thread shares the open lock file from fork until exec (O_CLOEXEC closes it only at exec):
        // StoreLock's explicit unlock on drop covers that for a store this process dropped, and the
        // wait covers a previous process that is still exiting. A real second store is still
        // refused, LOCK_WAIT later.
        let deadline = Instant::now() + LOCK_WAIT;
        while let Some(lock_file) = &lock_file {
            match lock_file.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(LOCK_POLL);
                }
                Err(fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let lock_file = lock_file.map(StoreLock);
        timings.lock_ms = ms(t);

        let t = Instant::now();
        // A read-only store never opens cards.sqlite at all (review R2 P1-3): another process may
        // write it at any time, and an immutable read would not see that. The rows are always
        // built in memory from the thread folders.
        let (index, rebuild) = if read_only.is_some() {
            (
                Index::in_memory()?,
                Some(RebuildReason::ReadOnly(
                    "cards.sqlite is not opened; rows built in memory from the thread folders"
                        .into(),
                )),
            )
        } else {
            Index::open(&root.join(INDEX_FILE), opts.fsync)?
        };
        timings.index_open_ms = ms(t);

        let epoch = Epoch::new(new_uuid());
        if read_only.is_none() {
            index.set_meta("epoch", epoch.as_str())?;
        }
        let initial_faults = opts.faults;
        let max_open_logs = opts.max_open_logs;
        let store = Store {
            root,
            opts,
            read_only,
            later_untouched: Mutex::new(Vec::new()),
            _lock: lock_file,
            slots: RwLock::new(HashMap::new()),
            shared: Mutex::new(Shared {
                index,
                epoch,
                next_card_seq: 1,
                cards: HashMap::new(),
                last_deletion_seq: 0,
                subs: Vec::new(),
                summaries: HashMap::new(),
                kids: HashMap::new(),
                loading: true,
            }),
            crashed: std::sync::atomic::AtomicBool::new(false),
            logs_opened: std::sync::atomic::AtomicU64::new(0),
            faults: Mutex::new(initial_faults),
            index_complete: std::sync::atomic::AtomicBool::new(true),
            create_pause: Mutex::new(None),
            delete_pause: Mutex::new(None),
            creating: Mutex::new(HashSet::new()),
            creating_done: std::sync::Condvar::new(),
            compact_pause: Mutex::new(None),
            sync_group: SyncGroup::default(),
            writers: Mutex::new(crate::writers::Writers::new(max_open_logs)),
            flush_waker: Mutex::new(None),
        };
        let mut report = StartupReport::empty();
        report.read_only = store.read_only.as_ref().map(|p| p.message.clone());

        let mut to_recover: Vec<ThreadId> = Vec::new();
        match rebuild {
            Some(reason) => {
                let t = Instant::now();
                let complete = store.rebuild_from_folders(&mut report)?;
                report.index = IndexOutcome::Rebuilt {
                    reason: reason.to_string(),
                    complete,
                };
                timings.rebuild_ms = ms(t);
            }
            None => {
                let t = Instant::now();
                let rows = {
                    let shared = lock(&store.shared);
                    match shared.index.load_all() {
                        Ok(rows) => Ok(rows),
                        Err(e) if index::is_corruption(&e) || index::is_damaged_row(&e) => {
                            Err(RebuildReason::Corrupt(e.to_string()))
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                match rows {
                    Ok(rows) => {
                        let mut rows = rows.into_iter();
                        while rows.len() != 0 {
                            // Bound transient decoded cards on large installations.
                            let batch: Vec<_> = rows.by_ref().take(1024).collect();
                            let decoded = index::decode_clean_rows(&batch)?;
                            for (row, doc) in batch.into_iter().zip(decoded) {
                                store.load_row(row, doc, &mut to_recover, &mut report)?;
                            }
                        }
                        timings.load_ms = ms(t);
                    }
                    Err(reason) => {
                        // Corruption found while reading rows: recreate and rebuild.
                        let t = Instant::now();
                        {
                            let mut shared = lock(&store.shared);
                            if store.read_only.is_some() {
                                // Read-only: the file stays as it is; the rows go to memory.
                                shared.index = Index::in_memory()?;
                            } else {
                                let path = store.root.join(INDEX_FILE);
                                shared.index.recreate(&path)?;
                                let epoch = shared.epoch.clone();
                                shared.index.set_meta("epoch", epoch.as_str())?;
                            }
                        }
                        {
                            let mut shared = lock(&store.shared);
                            shared.cards.clear();
                            shared.summaries.clear();
                            shared.kids.clear();
                        }
                        store
                            .slots
                            .write()
                            .unwrap_or_else(|p| p.into_inner())
                            .clear();
                        to_recover.clear();
                        let complete = store.rebuild_from_folders(&mut report)?;
                        report.index = IndexOutcome::Rebuilt {
                            reason: reason.to_string(),
                            complete,
                        };
                        timings.rebuild_ms = ms(t);
                    }
                }
            }
        }

        store.reconcile_restore_intents(&mut report)?;

        let t = Instant::now();
        for id in to_recover {
            store.recover_startup(&id, &mut report)?;
        }
        timings.recover_ms = ms(t);

        let t = Instant::now();
        let active: Vec<Arc<Mutex<Slot>>> = store
            .slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for slot in active {
            let mut slot = lock(&slot);
            if !matches!(slot.health, Health::Ready) {
                continue;
            }
            if store.read_only.is_some() {
                if needs_startup_check(&slot.fold, &slot.card) {
                    report.leave(&slot.id, "not settled: the data folder is read-only");
                }
                continue;
            }
            // Inputs admitted to start (startsRun) whose run never started: the start died with
            // the host. They stay queued; a store-written input.changed withdraws each admission
            // so live, replay and restart agree.
            let mut withdrawn: Vec<LogEvent> = slot
                .fold
                .starting_input_ids
                .iter()
                .map(|id| {
                    LogEvent::InputChanged(InputChanged {
                        input_id: id.clone(),
                        text: None,
                        mode: None,
                        cancelled: None,
                        position: None,
                        starts_run: Some(false),
                    })
                })
                .collect();
            if let Some(pending) = &slot.card.title_regeneration {
                withdrawn.push(LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    last_title_regeneration: Some(LastTitleRegeneration {
                        request_id: pending.request_id.clone(),
                        outcome: TitleRegenerationOutcome::Failed,
                        message: Some("The host restarted before the title was generated.".into()),
                        completed_at: now_rfc3339(),
                    }),
                    ..Default::default()
                })));
            }
            let Some(run_id) = slot.fold.active_run_id.clone() else {
                if !withdrawn.is_empty() {
                    store.settle(&mut slot, withdrawn, &mut report)?;
                }
                continue;
            };
            let outcome = if slot.fold.active_run_reached_engine {
                RunOutcome::Interrupted
            } else {
                RunOutcome::KnownUnknown
            };
            // v1 ProviderRuntimeRecoveryService.ts:370 expires requests the dead run was waiting on;
            // here they resolve as cancelled before the run is settled.
            let mut events: Vec<LogEvent> = slot
                .fold
                .open_requests
                .iter()
                .filter(|r| r.run_id.as_ref() == Some(&run_id) && r.kind != RequestKind::Resend)
                .flat_map(|r| {
                    let restartable = r.kind == RequestKind::Question
                        && r.origin != Some(goat2_contracts::RequestOrigin::Agent)
                        && r.restart_questions.as_ref().is_some_and(|questions| {
                            !questions.is_empty()
                                && questions.iter().all(|q| !q.question.trim().is_empty())
                        });
                    if restartable {
                        let mut resumed = r.clone();
                        resumed.response_mode = Some(goat2_contracts::RequestResponseMode::Message);
                        resumed.resumed_after_restart = Some(true);
                        vec![LogEvent::RequestOpened(resumed)]
                    } else {
                        vec![LogEvent::RequestResolved(RequestResolved {
                            request_id: r.request_id.clone(),
                            outcome: RequestOutcome::Cancel,
                            option_id: None,
                            text: Some(
                                "The host restarted before this request was answered.".into(),
                            ),
                            answers: None,
                        })]
                    }
                })
                .collect();
            // Legacy logs written before `input.steer_read` may have accepted steers whose
            // user-message echo is already persisted in the active run's log. Recover those as
            // `input.steer_read` so restart does not re-hold already-read steers, and group any
            // remaining unconfirmed steers + pending steers into ONE resend hold per thread.
            let echoed_steers = if !slot.fold.steered_inputs.is_empty() {
                match store.recover_echoed_steers(&slot, &run_id) {
                    Ok(echoed) => echoed,
                    Err(e) if is_refusal(&e) => {
                        report.leave(&slot.id, format!("not settled: {}", refusal_detail(&e)));
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            } else {
                std::collections::HashSet::new()
            };
            let mut unconfirmed_steers = Vec::new();
            for input in &slot.fold.steered_inputs {
                if echoed_steers.contains(&input.input_id) {
                    events.push(LogEvent::InputSteerRead(InputSteerRead {
                        input_id: input.input_id.clone(),
                        run_id: run_id.clone(),
                    }));
                } else {
                    unconfirmed_steers.push(input.input_id.clone());
                }
            }
            let unresolved_count = unconfirmed_steers.len() + slot.fold.pending_steers.len();
            let resend_id = fold::resend_request_id(&run_id);
            if unresolved_count > 1
                && !slot
                    .fold
                    .open_requests
                    .iter()
                    .any(|r| r.request_id == resend_id)
            {
                events.push(LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: resend_id,
                    run_id: Some(run_id.clone()),
                    item_id: None,
                    kind: RequestKind::Resend,
                    summary: goat2_contracts::text::clamp_chars(
                        &format!(
                            "{unresolved_count} earlier messages may not have been read. Resend unread or drop all?"
                        ),
                        goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                    ),
                    context: None,
                    options: None,
                    recommended: None,
                    item: None,
                    origin: None,
                    expires_at: None,
                    secret: None,
                    handoff: None,
                    code_cell_approval: None,
                }));
            }
            // Any remaining accepted steer has no durable read confirmation and no recorded
            // user-message echo: record its uncertain delivery before finishing the dead run so
            // replay groups it into the single resend hold alongside any pending steers.
            events.extend(unconfirmed_steers.into_iter().map(|input_id| {
                LogEvent::InputDelivered(InputDelivered {
                    input_id,
                    run_id: run_id.clone(),
                    delivered_as: DeliveredAs::Steer,
                    outcome: DeliveryOutcome::KnownUnknown,
                })
            }));
            events.extend(withdrawn);
            events.push(LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                run_id: run_id.clone(),
                outcome: outcome.clone(),
                reason: Some("The host restarted before the run finished.".into()),
                token_usage: None,
                model_unavailable: None,
            }));
            if store.settle(&mut slot, events, &mut report)? {
                report.settled.push(Settled {
                    thread_id: slot.id.to_string(),
                    run_id: run_id.to_string(),
                    outcome,
                });
            }
        }
        timings.settle_ms = ms(t);

        if store.read_only.is_none() {
            store.sweep_trash()?;
        }

        {
            let mut shared = lock(&store.shared);
            // From here on a parent whose child counts change is republished at a new cardSeq.
            shared.loading = false;
            report.threads = shared.cards.len();
        }
        report.logs_opened = store.logs_opened.load(std::sync::atomic::Ordering::Relaxed);
        timings.total_ms = ms(t_total);
        report.timings = timings;
        Ok((store, report))
    }

    fn threads_dir(&self) -> PathBuf {
        self.root.join(THREADS_DIR)
    }

    /// Scan the active run in `slot`'s hot log for persisted `TurnItemBody::UserMessage` echoes
    /// matching legacy accepted steers (runs written before `input.steer_read` existed). Each
    /// recorded echo is consumed at most once, matching by exact `message_id`/`item_id` ==
    /// `input_id` first and then by exact non-empty text appearing after the steer's acceptance
    /// sequence in the same `run_id`.
    fn recover_echoed_steers(
        &self,
        slot: &Slot,
        run_id: &RunId,
    ) -> Result<std::collections::HashSet<InputId>> {
        if slot.len <= slot.header_end || slot.fold.steered_inputs.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let path = slot.log_path();
        let file = log::open_read(&path)?;
        if self.read_only.is_none() {
            // Handle re-opened by path whose contents drive settlement events: must match the
            // hot log identity checked for this slot.
            match (slot.log_file_id, self.handle_identity(&file, &path)) {
                (Some(before), Some(now)) if before == now => {}
                (Some(_), Some(_)) => {
                    return Err(StoreError::CorruptLog {
                        thread: slot.id.to_string(),
                        detail: REPLACED_OUTSIDE.into(),
                    });
                }
                _ => return Err(self.identity_refusal(&slot.id, &slot.dir)),
            }
        }
        struct UserEcho {
            seq: u64,
            item_id: String,
            message_id: String,
            text: String,
            used: bool,
        }
        let mut accepted_seq: HashMap<InputId, u64> = HashMap::new();
        let mut echoes: Vec<UserEcho> = Vec::new();
        log::scan_back(&file, slot.header_end, slot.len, |_, raw| -> Result<bool> {
            let Ok(Parsed::Event(line)) = line::decode(raw) else {
                return Ok(true);
            };
            match &line.event {
                LogEvent::RunStarted(rs) if &rs.run_id == run_id => return Ok(false),
                LogEvent::Checkpoint(cp) if cp.fold.active_run_id.as_ref() != Some(run_id) => {
                    return Ok(false);
                }
                LogEvent::InputDelivered(d)
                    if &d.run_id == run_id
                        && d.delivered_as == DeliveredAs::Steer
                        && d.outcome == DeliveryOutcome::Accepted =>
                {
                    accepted_seq.entry(d.input_id.clone()).or_insert(line.seq);
                }
                LogEvent::ItemCompleted(ic) if &ic.run_id == run_id => {
                    if let TurnItemBody::UserMessage {
                        message_id, text, ..
                    } = &ic.item.body
                    {
                        echoes.push(UserEcho {
                            seq: line.seq,
                            item_id: ic.item.id.to_string(),
                            message_id: message_id.to_string(),
                            text: text.trim().to_owned(),
                            used: false,
                        });
                    }
                }
                _ => {}
            }
            Ok(true)
        })?;
        // scan_back walks newest -> oldest; reverse to forward chronological order.
        echoes.reverse();

        let mut echoed = std::collections::HashSet::new();
        // Pass 1: exact ID match (`message_id` or `item_id` == `input_id`).
        for steer in &slot.fold.steered_inputs {
            if let Some(echo) = echoes.iter_mut().find(|e| {
                !e.used
                    && (e.message_id == steer.input_id.as_str()
                        || e.item_id == steer.input_id.as_str())
            }) {
                echo.used = true;
                echoed.insert(steer.input_id.clone());
            }
        }
        // Pass 2: exact non-empty text match appearing after the steer was accepted.
        for steer in &slot.fold.steered_inputs {
            if echoed.contains(&steer.input_id) {
                continue;
            }
            let needle = steer.text.trim();
            if needle.is_empty() {
                continue;
            }
            let min_seq = accepted_seq.get(&steer.input_id).copied().unwrap_or(0);
            if let Some(echo) = echoes
                .iter_mut()
                .find(|e| !e.used && e.seq > min_seq && e.text == needle)
            {
                echo.used = true;
                echoed.insert(steer.input_id.clone());
            }
        }
        Ok(echoed)
    }

    fn thread_dir(&self, id: &ThreadId) -> PathBuf {
        self.threads_dir().join(id.as_str())
    }

    fn restore_intent_path(&self, id: &ThreadId) -> PathBuf {
        self.threads_dir()
            .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()))
    }

    fn faults(&self) -> Faults {
        *lock(&self.faults)
    }

    /// Identity of an open log handle at `path` (honours the injected lookup fault).
    fn file_identity(&self, file: &File, meta: &std::fs::Metadata, path: &Path) -> Option<FileId> {
        let faults = self.faults();
        if faults.fail_file_id || faults.fake_unsupported_volume {
            return None;
        }
        file_id(file, meta, path)
    }

    /// The volume problem of `dir` (honours the injected unsupported volume).
    fn volume_problem(&self, dir: &Path) -> Option<VolumeProblem> {
        volume_problem_with(&self.faults(), dir)
    }

    /// The entries of `threads/`. A read-only store never creates it, so a missing one is empty.
    fn thread_entries(&self) -> Result<Vec<fs::DirEntry>> {
        match fs::read_dir(self.threads_dir()) {
            Ok(entries) => Ok(entries.collect::<std::io::Result<_>>()?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.read_only.is_some() => {
                Ok(Vec::new())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Why an identity could not be read under `dir`: the volume problem, or a failed lookup.
    fn identity_hint(&self, dir: &Path) -> String {
        match self.volume_problem(dir) {
            Some(problem) => problem.message,
            None => {
                "the identity lookup failed; the next write tries again (on Windows the GOAT 2 \
                     data folder must be on a local NTFS or ReFS drive, set by GOAT2_DATA_DIR or \
                     goat2-host --data-dir)"
                    .into()
            }
        }
    }

    /// The write gate's refusal: the hot log's identity could not be read (on an unsupported volume,
    /// or a failed lookup), so nothing was written. Not a quarantine: a later write tries again.
    fn identity_refusal(&self, id: &ThreadId, dir: &Path) -> StoreError {
        StoreError::CorruptLog {
            thread: id.to_string(),
            detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", self.identity_hint(dir)),
        }
    }

    /// Every thread write is refused while the store is open read-only (coordinator decision 1).
    fn read_only_refusal(&self, id: &ThreadId) -> Result<()> {
        match &self.read_only {
            Some(problem) => Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message),
            }),
            None => Ok(()),
        }
    }

    /// V: refuse before anything is staged or written when the store is read-only or the data
    /// folder's volume is unsupported now.
    fn volume_refusal(&self, id: &ThreadId) -> Result<()> {
        self.read_only_refusal(id)?;
        match self.volume_problem(&self.threads_dir()) {
            Some(problem) => Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message),
            }),
            None => Ok(()),
        }
    }

    /// The identity of an open handle (honours the injected faults).
    fn handle_identity(&self, file: &File, path: &Path) -> Option<FileId> {
        let meta = file.metadata().ok()?;
        self.file_identity(file, &meta, path)
    }

    /// Startup settlement through the write gate. A refused write (identity unavailable) leaves the
    /// thread as it is and reports it, instead of failing the whole open.
    fn settle(
        &self,
        slot: &mut Slot,
        events: Vec<LogEvent>,
        report: &mut StartupReport,
    ) -> Result<bool> {
        match self.append_locked(slot, events) {
            Ok(_) => Ok(true),
            Err(e) if is_refusal(&e) => {
                report.leave(&slot.id, format!("not settled: {}", refusal_detail(&e)));
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Verify the log tail through the write gate (H). The handle is opened without truncating, and
    /// its identity is read and compared with `expected` (the identity recorded for the thread, or
    /// the baseline the caller just checked) before the tail is read or repaired. Repairs run on
    /// that same handle and only when its identity was read: a read-only store leaves a needed
    /// repair undone ([log::Tail::pending]); an unreadable identity refuses it (nothing written).
    fn verify_tail_checked(
        &self,
        id: &ThreadId,
        path: &Path,
        expected: Option<FileId>,
    ) -> Result<CheckedTail> {
        let writable = self.read_only.is_none();
        let file = log::open_for_verify(path, writable).map_err(|e| tail_error(id, e))?;
        // Fail closed (review R1 P1-3): on a writable store a handle whose identity cannot be read
        // drives nothing (no repair, fold, cache or row). Only a read-only store, which writes
        // nothing, reads a log without its identity.
        let identity = if writable {
            match self.handle_identity(&file, path) {
                Some(identity) => Some(identity),
                None => return Err(self.identity_refusal(id, path.parent().unwrap_or(path))),
            }
        } else {
            None
        };
        if let (Some(before), Some(now)) = (expected, identity)
            && before != now
        {
            return Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: REPLACED_OUTSIDE.into(),
            });
        }
        let tail = log::verify_tail(&file, path, self.opts.fsync, identity.is_some())
            .map_err(|e| tail_error(id, e))?;
        if writable && tail.pending.is_some() {
            return Err(self.identity_refusal(id, path.parent().unwrap_or(path)));
        }
        Ok(CheckedTail {
            file,
            identity,
            tail,
        })
    }

    /// Rewrite the hot log from `src`, whose identity `src_id` the caller checked, through the write
    /// gate: the new file's identity is read on its own handle (a unique `create_new` partial)
    /// before a byte is written, and `goat.jsonl` is checked against `src_id` again immediately
    /// before the rename. That last check narrows but does not close the window against a process
    /// of the same user swapping the file in the same instant (lane doc, "Narrowed guarantee").
    /// Returns the new length and the new file's identity (a rename keeps it).
    #[allow(clippy::too_many_arguments)]
    fn rewrite_hot_checked(
        &self,
        id: &ThreadId,
        dir: &Path,
        src: &File,
        src_id: FileId,
        header_end: u64,
        cut: u64,
    ) -> Result<(u64, FileId)> {
        let path = dir.join(LOG_FILE);
        let refused: std::cell::RefCell<Option<StoreError>> = std::cell::RefCell::new(None);
        let new_id: std::cell::Cell<Option<FileId>> = std::cell::Cell::new(None);
        let result = segment::rewrite_hot(
            dir,
            src,
            header_end,
            cut,
            self.opts.fsync,
            &mut |file, partial| {
                new_id.set(self.handle_identity(file, partial));
                if new_id.get().is_none() {
                    *refused.borrow_mut() = Some(self.identity_refusal(id, dir));
                    return Err(std::io::Error::other("write gate refused the new hot log"));
                }
                Ok(())
            },
            &mut || {
                let now = File::open(&path)
                    .ok()
                    .and_then(|f| self.handle_identity(&f, &path));
                match now {
                    Some(now) if now == src_id => Ok(()),
                    Some(_) => {
                        *refused.borrow_mut() = Some(StoreError::CorruptLog {
                            thread: id.to_string(),
                            detail: REPLACED_OUTSIDE.into(),
                        });
                        Err(std::io::Error::other("goat.jsonl was replaced"))
                    }
                    None => {
                        *refused.borrow_mut() = Some(self.identity_refusal(id, dir));
                        Err(std::io::Error::other("write gate refused the swap"))
                    }
                }
            },
        );
        match result {
            Ok(len) => match new_id.get() {
                Some(identity) => Ok((len, identity)),
                None => Err(self.identity_refusal(id, dir)),
            },
            Err(e) => Err(refused.into_inner().unwrap_or_else(|| e.into())),
        }
    }

    /// Open a log for reading (honours injected read faults).
    fn open_log_read(&self, path: &Path) -> std::io::Result<File> {
        if self.faults().fail_log_reads {
            return Err(injected("log read"));
        }
        log::open_read(path)
    }

    fn sync_file(&self, file: &File) -> std::io::Result<()> {
        if self.faults().fail_log_syncs {
            return Err(injected("log sync"));
        }
        self.sync_group.sync(file)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if !self.crashed.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = self.flush();
        }
    }
}

/// Fault hooks for crash tests and benchmarks. Not part of the API.
pub mod testing {
    use super::*;

    /// Make every `create_thread` wait on `reached` and then `release` right before it announces
    /// the new card (`None` turns the pause off).
    pub fn pause_creates_before_announce(
        store: &Store,
        barriers: Option<(Arc<std::sync::Barrier>, Arc<std::sync::Barrier>)>,
    ) {
        *lock(&store.create_pause) = barriers;
    }

    /// Make every compaction wait on `reached` and then `release` right before it writes its segment
    /// (without the thread lock); `None` turns the pause off.
    pub fn pause_compactions(
        store: &Store,
        barriers: Option<(Arc<std::sync::Barrier>, Arc<std::sync::Barrier>)>,
    ) {
        *lock(&store.compact_pause) = barriers;
    }

    /// Make `delete_thread` wait on the four barriers (see `Store::delete_pause`); `None` turns
    /// the pause off.
    pub fn pause_deletes(store: &Store, barriers: Option<[Arc<std::sync::Barrier>; 4]>) {
        *lock(&store.delete_pause) = barriers;
    }

    /// Distinct index-loaded slots whose log has been touched since this clean reopen.
    pub fn verified_slots(store: &Store) -> usize {
        store
            .slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .filter(|slot| !matches!(lock(slot).health, Health::Unverified))
            .count()
    }

    /// How many append handles the store holds open.
    pub fn open_logs(store: &Store) -> usize {
        lock(&store.writers).len()
    }

    /// Change the injected faults of a running store.
    pub fn set_faults(store: &Store, faults: Faults) {
        *lock(&store.faults) = faults;
    }

    /// The identity recorded for a thread's hot log (Debug text), if any.
    pub fn log_identity(store: &Store, id: &ThreadId) -> Option<String> {
        let entry = store.slot(id)?;
        let slot = lock(&entry);
        slot.log_file_id.map(|f| format!("{f:?}"))
    }

    /// Drop the store without flushing batched card writes, as a crash would.
    pub fn crash(store: Store) {
        store
            .crashed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        drop(store);
    }

    /// Run `create_thread` and stop after step 1 (intent), 2 (folder), 3 (inside the log write:
    /// half a header) or 4 (log written, card.json and row not yet).
    ///
    /// Only with the `testing` feature (or in this crate's unit tests): step 3 writes half a header
    /// with no identity check, which product builds must not be able to do.
    #[cfg(any(test, feature = "testing"))]
    pub fn create_thread_stopping_after(
        store: &Store,
        id: ThreadId,
        created: ThreadCreated,
        step: u8,
    ) -> Result<ThreadCard> {
        store.create_thread_inner(Some(id), created, step)
    }

    /// Run `delete_thread` and stop right after the folder moved to trash.
    pub fn delete_thread_stopping_after_rename(store: &Store, id: &ThreadId) -> Result<()> {
        store.delete_thread_inner(id, true).1
    }
}

/// Recursively fsync every regular file and subdirectory bottom-up so a restored thread tree
/// (log, sealed segments, blobs, attachments, uploads) is durable before rename and before the
/// host retires its recovery snapshot.
fn sync_tree(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            sync_tree(&path)?;
        } else if ft.is_file() {
            #[cfg(unix)]
            let file = File::open(&path)?;
            #[cfg(not(unix))]
            let file = fs::OpenOptions::new().write(true).open(&path)?;
            file.sync_all()?;
        }
    }
    sync_dir(dir)
}

/// A row startup must reopen: a run is active, or an input was admitted to start a run that may
/// never have started (settlement withdraws it).
fn needs_startup_check(fold: &Fold, card: &ThreadCard) -> bool {
    fold.active_run_id.is_some()
        || !fold.starting_input_ids.is_empty()
        || card.title_regeneration.is_some()
}

#[cfg(test)]
mod tests;
