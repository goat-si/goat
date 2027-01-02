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
    atomic_write, line_time, new_uuid, now_rfc3339, random_hex, sync_dir, validate_new_thread_id,
    validate_thread_id,
};
use crate::index::{self, INDEX_FILE, Index, RebuildReason};
use crate::line::{self, Parsed};
use crate::log::{self, LOG_FILE, PendingRepair, Repair, Tail, TailError};
use crate::segment;
use crate::syncgroup::SyncGroup;

mod card_counts;
mod cold;
mod compact;
mod compact_queue;
mod connector_purge;
mod create;
mod file_identity;
mod gate_delete;
mod lifecycle;
mod lineage_cache;
mod lineage_ops;
#[cfg(test)]
mod rc2_machine_tests;
mod read;
mod read_after;
#[cfg(test)]
mod read_after_tests;
mod recover_thread;
mod recovery;
mod recovery_append;
mod rollups;
mod rows;
mod types;
mod write;

pub use card_counts::CardStatusCounts;
pub use cold::{ColdPolicy, ColdReport};
pub use connector_purge::ConnectorPurgeReport;
pub use file_identity::*;
pub use lineage_cache::{LINEAGE_LRU_CAPACITY, ThreadLineage};
pub use recover_thread::RecoveredThread;
use recover_thread::Settlement;
pub use rollups::{FirstCards, GroupCards, PassClaim, Resolved, Rollups};
use types::injected;
pub use types::*;
pub use write::{DrainReport, SHUTDOWN_DRAIN_BUDGET};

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
    /// This store swapped (or may have swapped) the hot file and could not finish: the recorded
    /// identity may name the old one ([Store::recover_thread]).
    swap_uncertain: bool,
    /// Queued inputs whose cancellation could not be written. The thread takes no writes until
    /// [Store::recover_thread] has written them.
    unconfirmed_cancels: Vec<InputId>,
    /// This process has not yet settled what the last one left open: the first touch does.
    unsettled: bool,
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
    /// Searches retain a log snapshot after unlocking the slot. Windows replacements
    /// must wait for those readers. Always acquire the slot first, never in reverse.
    #[cfg(windows)]
    log_snapshots: Arc<RwLock<()>>,
    /// The thread's head (`appliedSeq`) when [Store::compact_cold_thread] last finished with it in
    /// this process, so the background pass does not read the same cold thread again.
    cold_seq: Option<u64>,
    /// The fold's native agent history (C5-8) is in memory. The index doc leaves it out to keep
    /// startup small, so a slot loaded from an index row restores it from card.json (or a replay)
    /// before it folds a line or writes its cache.
    native_loaded: bool,
    /// Thread's `applied_seq` when this boot opened (0 for threads created in this boot).
    boot_applied_seq: u64,
    /// Whether this boot already persisted `(thread_id, current_run_seq, boot_applied_seq)`.
    recorded_boot_bound: bool,
    subs: Vec<SyncSender<ThreadUpdate>>,
}

impl Slot {
    /// The caller holds the slot lock, so no new search can start after this returns.
    #[cfg(windows)]
    fn wait_for_log_snapshots(&self) {
        drop(
            self.log_snapshots
                .write()
                .unwrap_or_else(|p| p.into_inner()),
        );
    }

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
    event_log: index::event_log_lineage::EventLogLineage,
    lineage_cache: lineage_cache::LineageLruCache,
    next_card_seq: u64,
    cards: card_counts::CardSet,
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
        let lineage_changed = match self.cards.get(&card.id) {
            Some(held) => {
                held.parent != card.parent
                    || held.forked_from != card.forked_from
                    || held.side_chat_of != card.side_chat_of
                    || held.launched_by != card.launched_by
                    || held.kind != card.kind
            }
            // A newly appearing card may complete a previously missing ancestor link.
            None => !self.lineage_cache.is_empty(),
        };
        if lineage_changed {
            self.lineage_cache.clear();
        }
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
        self.event_log.forget_thread(id.as_str());
        self.lineage_cache.clear();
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
    cold_log: cold::ColdLog,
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
    cleanly_closed: std::sync::atomic::AtomicBool,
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
    /// Compactions planned by appends, run by the background worker once one is started.
    compact_queue: Arc<compact_queue::CompactQueue>,
    /// Log syncs share drive cache flushes across threads (Apple group commit).
    sync_group: SyncGroup,
    /// Open append handles, at most [StoreOptions::max_open_logs] (least recently used closed).
    writers: Mutex<crate::writers::Writers>,
    /// Called when something waits for [Store::flush] ([Store::set_flush_waker]).
    flush_waker: Mutex<Option<FlushWaker>>,
    /// Background passes over the group rollups.
    passes: rollups::Passes,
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

/// A contended lock is waited for off the Tokio async workers ([crate::lock_off_async_workers]):
/// a thread's slot is held across its log's sync, and every reader of the thread waits for it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    crate::lock_off_async_workers(m).unwrap_or_else(|poisoned| poisoned.into_inner())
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
    /// Log sequence of the checkpoint that populated `card`'s repository identity (0 if none).
    identity_checkpoint_seq: u64,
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
    card.woke_at = None;
    card.start_hold = None;
    card.run_stop = None;
    // Derived from the local children in memory (Shared::counts_for), never persisted.
    card.children = ChildCounts::default();
    // Projected by Host::serve_card from ForgeHost/pr_watch and actor runtime, never persisted.
    card.pull_requests = None;
    card.background_wake = false;
    card.queue_held = false;
    card.queue_revision = None;
    card.pre_compaction_recommended = false;
    card.cache_keep_warm = None;
    card.can_promote_to_steer = None;
    card.active_background_processes = None;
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

impl Drop for Store {
    fn drop(&mut self) {
        self.compact_queue.stop();
        if !self.crashed.load(std::sync::atomic::Ordering::Relaxed)
            && !self
                .cleanly_closed
                .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            let flushed = self.flush();
            if self.read_only.is_none() && flushed.is_ok() {
                let shared = lock(&self.shared);
                if !shared.loading {
                    let _ = shared.index.maintain();
                    if index::os_boot_id().is_some() {
                        let _ = shared
                            .index
                            .set_meta_durable(index::META_UNCLEAN_BOOT_ID, "");
                    }
                }
            }
        }
    }
}

/// Fault hooks for crash tests and benchmarks. Not part of the API.
pub mod testing {
    use super::*;

    /// Hold every log sync of `store` at its barrier (after the lines are written, before they are
    /// synced) until the returned guard drops.
    pub fn hold_log_syncs(store: &Store) -> LogSyncHold<'_> {
        store.sync_group.hold.set(true);
        LogSyncHold(store)
    }

    /// [hold_log_syncs]: released on drop.
    pub struct LogSyncHold<'a>(&'a Store);

    impl LogSyncHold<'_> {
        /// Whether `n` log syncs are waiting at the held barrier within `timeout`.
        pub fn wait_for_waiters(&self, n: usize, timeout: std::time::Duration) -> bool {
            self.0.sync_group.hold.wait_for_waiters(n, timeout)
        }
    }

    impl Drop for LogSyncHold<'_> {
        fn drop(&mut self) {
            self.0.sync_group.hold.set(false);
        }
    }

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

    /// Compactions planned and waiting for the background worker (not counting a running one).
    pub fn queued_compactions(store: &Store) -> usize {
        super::compact_queue::queued(store)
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
        store.create_thread_inner(Some(id), created, step, None)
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
