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

/// Unique keys for slots' append handles (see [Slot::log_key]).
static NEXT_LOG_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Identity of an open file. Each platform builds only its own variants, and identities compare
/// only within one variant (derived PartialEq): a value from another scheme is never "the same".
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileId {
    /// Unix: device and inode, from fstat of the open handle, plus what tells a new file from the
    /// one it replaced when the file system hands the freed inode number out again (ext4 does so
    /// at once, fuck-powershell case ext4-inode-reuse): the birth time (statx, None where the
    /// file system does not record it) and on Linux the inode generation (FS_IOC_GETVERSION, None
    /// where the file system does not answer it). Neither changes when the store appends, and a
    /// value missing on one side and present on the other never compares equal. Where a file
    /// system offers neither, only device and inode remain, as before.
    Unix {
        dev: u64,
        ino: u64,
        birth: Option<(u64, u32)>,
        generation: Option<u32>,
    },
    /// Windows `FileIdInfo`: 64-bit volume serial number and 128-bit file id (unique on NTFS
    /// and ReFS).
    WinIdInfo { serial: u64, id: u128 },
    /// Windows, NTFS only, where `FileIdInfo` is unsupported: 32-bit volume serial number and
    /// 64-bit file index (unique on NTFS; Microsoft documents it as not unique on ReFS).
    WinNtfsIndex { serial: u32, index: u64 },
}

/// Why `GetFileInformationByHandleEx(FileIdInfo)` gave no answer.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileIdInfoError {
    /// The file system does not implement the class (invalid parameter / function, not
    /// supported).
    Unsupported,
    /// Any other error, possibly transient.
    Failed,
}

/// Identity of the open handle `file` at `path`; `meta` must come from `file.metadata()`.
/// Unix reads device and inode from `meta` (fstat of the same handle). Windows asks the handle
/// itself (see [windows_identity]) and trusts it only on a local NTFS or ReFS drive. None when the
/// identity cannot be read with certainty: the store then refuses to append and the recovery check
/// refuses (see [Store::writer] and `check_recovery_head`).
fn file_id(file: &File, meta: &std::fs::Metadata, path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(FileId::Unix {
            dev: meta.dev(),
            ino: meta.ino(),
            birth: meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| (d.as_secs(), d.subsec_nanos())),
            generation: inode_generation(file),
        })
    }
    #[cfg(windows)]
    {
        let _ = meta;
        windows_file_id(file, path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, meta, path);
        None
    }
}

/// The inode generation of the open handle (ext4, XFS, Btrfs and others answer
/// FS_IOC_GETVERSION). A file system hands a reused inode number a new generation, so this tells
/// a recreated file from the one it replaced. None where the file system does not answer.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn inode_generation(file: &File) -> Option<u32> {
    use std::os::fd::AsRawFd;
    // The kernel writes an int (ext4, XFS and Btrfs all put_user an int to the argument).
    let mut generation: libc::c_int = 0;
    // SAFETY: the descriptor is open for the call's duration and the argument points to an int
    // the kernel may write.
    let rc = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            libc::FS_IOC_GETVERSION,
            &mut generation as *mut libc::c_int,
        )
    };
    (rc == 0).then_some(generation as u32)
}
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn inode_generation(_file: &File) -> Option<u32> {
    None
}

/// The Windows identity from the handle's answers (pure, so tests can inject them). `fs_name` is
/// the file system of a LOCAL volume (None for a network drive, or when it cannot be read).
/// Trusted only on NTFS and ReFS: `FileIdInfo` there; the 64-bit file index only on NTFS when
/// `FileIdInfo` is unsupported. Everything else is None: FAT/exFAT and network shares (where
/// Microsoft documents that file ids may change), unknown file systems, and a failed
/// `FileIdInfo` lookup on a volume that has it (never a silent switch to the index). With None
/// the store fails closed: thread writes on such a volume are refused with a message that names
/// the volume and asks to move the data folder (GOAT2_DATA_DIR / --data-dir) to an NTFS or ReFS
/// drive, instead of risking a write to a file it cannot prove is its own.
#[allow(dead_code)]
fn windows_identity(
    file_id_info: std::result::Result<(u64, u128), FileIdInfoError>,
    fs_name: impl FnOnce() -> Option<String>,
    file_index: impl FnOnce() -> Option<(u32, u64)>,
) -> Option<FileId> {
    let fs = fs_name();
    match (fs.as_deref(), file_id_info) {
        (Some("NTFS" | "ReFS"), Ok((serial, id))) => Some(FileId::WinIdInfo { serial, id }),
        (Some("NTFS"), Err(FileIdInfoError::Unsupported)) => {
            file_index().map(|(serial, index)| FileId::WinNtfsIndex { serial, index })
        }
        _ => None,
    }
}

/// What about a Windows data folder's volume keeps the store from trusting file ids, in words for
/// the person; None for a local NTFS or ReFS drive. `remote`: the drive is a network drive (None:
/// its type could not be read); `fs`: the file system name the volume reports.
#[allow(dead_code)]
fn unsupported_volume_kind(remote: Option<bool>, fs: Option<&str>) -> Option<String> {
    match (remote, fs) {
        (Some(true), _) => Some("a network share".into()),
        (None, _) => Some("a drive whose type could not be read".into()),
        (Some(false), Some("NTFS" | "ReFS")) => None,
        (Some(false), None | Some("")) => {
            Some("a volume whose file system could not be read".into())
        }
        (Some(false), Some(fs)) => {
            let article = if fs.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
                "an"
            } else {
                "a"
            };
            Some(format!("{article} {fs} volume"))
        }
    }
}

/// The person-facing text for a data folder on `kind` (see [unsupported_volume_kind]).
fn volume_problem_message(kind: &str) -> String {
    format!(
        "the GOAT 2 data folder is on {kind}, and on Windows it must be on a local NTFS or ReFS \
         drive (this volume gives no file identity the store can trust): move the data folder to \
         an NTFS or ReFS drive and point GOAT2_DATA_DIR (or goat2-host --data-dir) at it"
    )
}

/// A data folder the store cannot keep safely (Windows: not on a local NTFS or ReFS drive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeProblem {
    /// The volume in words, e.g. "an exFAT volume", "a network share".
    pub kind: String,
    /// What the person should do, naming GOAT2_DATA_DIR / --data-dir.
    pub message: String,
}

/// Checks the volume of an existing folder (the data dir). Always None off Windows.
pub fn data_dir_volume_problem(dir: &Path) -> Option<VolumeProblem> {
    #[cfg(windows)]
    {
        let (remote, fs) = windows_volume_of_path(dir);
        unsupported_volume_kind(remote, fs.as_deref()).map(|kind| VolumeProblem {
            message: volume_problem_message(&kind),
            kind,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// (is a network drive, file system name) of the volume holding `path`; None where unreadable.
#[cfg(windows)]
fn windows_volume_of_path(path: &Path) -> (Option<bool>, Option<String>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    // GetDriveTypeW results (WindowsProgramming): unknown, no root dir, remote.
    const DRIVE_UNKNOWN: u32 = 0;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_REMOTE: u32 = 4;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut root = vec![0u16; wide.len().max(261) + 1];
    // SAFETY: `wide` is NUL-terminated; `root` is writable for the length passed.
    let ok = unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if ok == 0 {
        return (None, None);
    }
    // SAFETY: `root` holds a NUL-terminated volume path written above.
    let remote = match unsafe { GetDriveTypeW(root.as_ptr()) } {
        DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR => None,
        DRIVE_REMOTE => Some(true),
        _ => Some(false),
    };
    let mut name = [0u16; 261];
    // SAFETY: `root` is NUL-terminated; every optional out pointer is null (not wanted) and
    // `name` is writable for the length passed.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    let fs = (ok != 0).then(|| {
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        String::from_utf16_lossy(&name[..end])
    });
    (remote, fs)
}

#[cfg(windows)]
fn windows_file_id(file: &File, path: &Path) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ID_128, FILE_ID_INFO, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    };

    let handle = file.as_raw_handle();
    let mut info = FILE_ID_INFO {
        VolumeSerialNumber: 0,
        FileId: FILE_ID_128 {
            Identifier: [0; 16],
        },
    };
    // SAFETY: `handle` is the open handle owned by `file`, alive for this call; `info` is a
    // writable FILE_ID_INFO and the size passed is its size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    let file_id_info = if ok != 0 {
        Ok((
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier),
        ))
    } else {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .map(|c| c as u32);
        match code {
            Some(ERROR_INVALID_PARAMETER | ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => {
                Err(FileIdInfoError::Unsupported)
            }
            _ => Err(FileIdInfoError::Failed),
        }
    };
    // The file system of the handle's volume, only when the path's drive is local: a network
    // share reports its server's file system (often NTFS) but gives no stable ids.
    let fs_name = || {
        let (remote, _) = windows_volume_of_path(path);
        if remote != Some(false) {
            return None;
        }
        let mut name = [0u16; 261];
        // SAFETY: `handle` is open; every optional out pointer is null (not wanted) and `name`
        // is writable for the length passed.
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                handle,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        (ok != 0).then(|| {
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end])
        })
    };
    let file_index = || {
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid (integers and FILETIMEs only).
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `handle` is the open handle owned by `file`; `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle, &raw mut info) };
        (ok != 0).then(|| {
            (
                info.dwVolumeSerialNumber,
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            )
        })
    };
    windows_identity(file_id_info, fs_name, file_index)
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
                        Err(e) if index::is_corruption(&e) => {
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

    /// False when the last index rebuild could not index every folder: the card list is degraded
    /// until a later start rebuilds it completely.
    pub fn index_complete(&self) -> bool {
        self.index_complete
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn new_slot(&self, id: ThreadId, mut card: ThreadCard, fold: Fold, health: Health) -> Slot {
        strip_wire_only(&mut card);
        Slot {
            dir: self.thread_dir(&id),
            id,
            card,
            fold,
            health,
            header_end: 0,
            len: 0,
            synced_len: 0,
            log_key: NEXT_LOG_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            log_gen: 0,
            log_file_id: None,
            durable_dirty: false,
            stale: false,
            cache_error: None,
            hints: BTreeMap::new(),
            last_checkpoint: None,
            hot_checkpoint_bytes: 0,
            compacting: false,
            native_loaded: true,
            subs: Vec::new(),
        }
    }

    fn insert_slot(&self, slot: Slot) {
        let mut slot = slot;
        // A card cached by an older build can lack a count the fold now derives (step 3h-2
        // `openResends`): correct it before installing the card in memory.
        fold::refresh_counts(&mut slot.card, &slot.fold);
        let id = slot.id.clone();
        {
            let mut shared = lock(&self.shared);
            // Cards keep their stored cardSeq; new or out-of-range ones get the next one.
            let publish = slot.card.card_seq == 0 || slot.card.card_seq >= shared.next_card_seq;
            shared.put(&mut slot.card, &slot.fold, publish);
            shared.next_card_seq = shared.next_card_seq.max(slot.card.card_seq + 1);
        }
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, Arc::new(Mutex::new(slot)));
    }

    fn load_row(
        &self,
        row: index::Row,
        clean_doc: Option<CardFile>,
        to_recover: &mut Vec<ThreadId>,
        report: &mut StartupReport,
    ) -> Result<()> {
        let id = ThreadId::new(row.id.clone());
        let needs_check = row.dirty || row.creating || row.active_run;
        // A create in progress never trusts a cached card: the row may still hold the card of an
        // earlier thread with the same id.
        let doc = if row.creating {
            None
        } else if !needs_check {
            clean_doc
        } else {
            row.doc.as_deref().and_then(index::decode_doc)
        };
        match doc {
            Some(file) if !needs_check => {
                let mut slot = self.new_slot(id, file.card, file.fold, Health::Unverified);
                slot.native_loaded = false;
                self.insert_slot(slot);
            }
            Some(file) => {
                let mut slot = self.new_slot(id.clone(), file.card, file.fold, Health::Unverified);
                slot.durable_dirty = row.dirty;
                slot.native_loaded = false;
                self.insert_slot(slot);
                to_recover.push(id);
            }
            None => {
                // No usable cached card: a create in progress, or a row to rebuild from the folder.
                let dir = self.thread_dir(&id);
                let log_path = dir.join(LOG_FILE);
                let dir_meta = self.probe(&dir)?;
                let log_meta = match dir_meta {
                    Some(_) => self.probe(&log_path)?,
                    None => None,
                };
                if row.creating {
                    // Abandon only a create that provably never committed its one log write.
                    // The handle that decides is identity-checked first (review R1 P1-4): when
                    // its identity cannot be read the folder and the row stay, reported.
                    let committed = match log_meta {
                        None => false,
                        Some(_) => match self.create_committed(&id, &log_path) {
                            Ok(committed) => committed,
                            Err(e) if is_refusal(&e) => {
                                report.leave(&id, refusal_detail(&e));
                                return Ok(());
                            }
                            Err(e) => return Err(e),
                        },
                    };
                    if !committed {
                        if self.read_only.is_some() {
                            report
                                .leave(&id, "unfinished create kept: the data folder is read-only");
                            return Ok(());
                        }
                        self.abandon_create(&id)?;
                        report.abandoned_creates.push(row.id);
                        return Ok(());
                    }
                } else if dir_meta.is_none() {
                    if self.read_only.is_some() {
                        report.leave(&id, "unfinished delete kept: the data folder is read-only");
                        return Ok(());
                    }
                    self.finish_missing_folder_delete(&id)?;
                    report.removed_deleted.push(row.id);
                    return Ok(());
                } else if log_meta.is_none() {
                    report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail: "goat.jsonl is missing".into(),
                    });
                    return Ok(());
                }
                match self.replay_folder(&id, None) {
                    Ok(Some(replayed)) => {
                        if let Some(note) = &replayed.untouched {
                            report.leave(&id, note.clone());
                        }
                        let mut slot = self.new_slot(
                            id.clone(),
                            replayed.card,
                            replayed.fold,
                            Health::Unverified,
                        );
                        slot.health = replayed.health;
                        slot.log_file_id = replayed.identity;
                        slot.durable_dirty = row.dirty;
                        self.insert_slot(slot);
                        to_recover.push(id);
                    }
                    Ok(None) => report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail: "no thread.created line".into(),
                    }),
                    Err(e) if is_refusal(&e) => report.leave(&id, refusal_detail(&e)),
                    Err(StoreError::CorruptLog { detail, .. }) => report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail,
                    }),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    /// A dirty row whose folder is gone: make the rename durable first (a power loss could still
    /// undo it), then clear this thread's leftover trash and drop the row. A failed sync fails
    /// `open` and keeps the row.
    fn finish_missing_folder_delete(&self, id: &ThreadId) -> Result<()> {
        self.sync_threads_dir()?;
        self.clear_trash(id)?;
        lock(&self.shared).index.delete(id.as_str())?;
        Ok(())
    }

    /// Sync `threads/` so earlier renames (deletes moving folders to trash) survive a power loss.
    fn sync_threads_dir(&self) -> Result<()> {
        if self.faults().fail_delete_dir_sync {
            return Err(StoreError::Io(injected("threads directory sync")));
        }
        if self.opts.fsync {
            sync_dir(&self.threads_dir())?;
        }
        Ok(())
    }

    /// Reconcile any durable `.restore-intent-<id>` markers left by a crash during
    /// `restore_thread_dir`. If the folder was renamed into `threads/<id>` before `cards.sqlite`
    /// recorded its row, finish indexing it (or roll back an incomplete/corrupt folder so the
    /// delete receipt remains retryable).
    fn reconcile_restore_intents(&self, report: &mut StartupReport) -> Result<()> {
        let mut entries = Vec::new();
        for entry in self.thread_entries()? {
            let name = entry.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_prefix(RESTORE_INTENT_PREFIX))
            {
                entries.push((id.to_owned(), entry));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, entry) in entries {
            let id_str = id.as_str();
            let intent_path = entry.path();
            if self.read_only.is_some() {
                report.leave(
                    &ThreadId::new(id_str),
                    "interrupted restore not reconciled: the data folder is read-only",
                );
                continue;
            }
            if validate_thread_id(id_str).is_err() {
                let _ = fs::remove_file(&intent_path);
                continue;
            }
            let id = ThreadId::new(id_str);
            if self.slot(&id).is_some() {
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                continue;
            }
            let dir = self.thread_dir(&id);
            if self.probe(&dir)?.is_none() {
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                continue;
            }
            // The staged folder was renamed into place before a crash prevented index upsert.
            // Sync threads/ first so the rename is durable, then finish indexing or roll back.
            self.sync_threads_dir()?;
            let rollback_unindexed = || -> Result<()> {
                let trash = self.threads_dir().join(format!(
                    ".trash-restore-{}-{}",
                    id.as_str(),
                    new_uuid()
                ));
                if fs::rename(&dir, &trash).is_ok() {
                    self.sync_threads_dir()?;
                    let _ = fs::remove_dir_all(&trash);
                } else {
                    let _ = fs::remove_dir_all(&dir);
                }
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                Ok(())
            };

            let replayed = match self.replay_folder(&id, None) {
                Ok(Some(replayed)) => replayed,
                // Refused by the write gate: nothing is known to be wrong with the folder, so it
                // is neither indexed nor rolled back; the next start tries again.
                Err(e) if is_refusal(&e) => {
                    report.leave(&id, refusal_detail(&e));
                    continue;
                }
                Ok(None) | Err(StoreError::CorruptLog { .. }) => {
                    rollback_unindexed()?;
                    continue;
                }
                Err(err) => return Err(err),
            };
            let mut slot = self.new_slot(id.clone(), replayed.card, replayed.fold, replayed.health);
            slot.header_end = replayed.tail.header_end;
            slot.len = replayed.tail.len;
            slot.synced_len = 0;
            slot.log_file_id = replayed.identity;
            if self.opts.fsync {
                sync_tree(&dir)?;
            }
            self.persist_durable(&mut slot)?;
            self.insert_slot(slot);
            report.repaired.push(Repaired {
                thread_id: id.to_string(),
                repair: "reconciled interrupted restore".into(),
            });
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
        }
        Ok(())
    }

    /// Remove every leftover `.trash-*` and `.restore-staging-*` folder once the renames that
    /// made them are durable. A crash after a delete dropped its row, a same-id create after a
    /// delete whose rename sync failed, or an interrupted restore staging copy leaves folders no
    /// row points at. A failed sync keeps the trash for a later start.
    fn sweep_trash(&self) -> Result<()> {
        let mut trash = Vec::new();
        for entry in fs::read_dir(self.threads_dir())? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".trash-") || n.starts_with(RESTORE_STAGING_PREFIX))
            {
                trash.push(entry.path());
            }
        }
        if trash.is_empty() || self.sync_threads_dir().is_err() {
            return Ok(());
        }
        for path in trash {
            let _ = fs::remove_dir_all(path);
        }
        Ok(())
    }

    /// Remove this thread's leftover trash folders. Call only after `sync_threads_dir` succeeded.
    fn clear_trash(&self, id: &ThreadId) -> Result<()> {
        let prefix = format!(".trash-{}-", id.as_str());
        for entry in fs::read_dir(self.threads_dir())? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(&prefix))
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(())
    }

    /// Metadata of `path`: `None` when it does not exist; any other error propagates.
    fn probe(&self, path: &Path) -> Result<Option<fs::Metadata>> {
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("probe")));
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(meta)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// True when the log holds a newline-terminated first event line: `create_thread` writes the
    /// header and `thread.created` in one write, so anything less never committed.
    ///
    /// On a writable store the handle's identity is read before its contents are (the write gate's
    /// H): an unreadable identity is the write gate's refusal, and nothing is decided from it.
    fn create_committed(&self, id: &ThreadId, path: &Path) -> Result<bool> {
        use std::io::Read;
        let mut file = self.open_log_read(path)?;
        if self.read_only.is_none() && self.handle_identity(&file, path).is_none() {
            return Err(self.identity_refusal(id, path.parent().unwrap_or(path)));
        }
        let mut buf = [0u8; 64 * 1024];
        let mut newlines = 0;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(false);
            }
            newlines += buf[..n].iter().filter(|&&b| b == b'\n').count();
            if newlines >= 2 {
                return Ok(true);
            }
        }
    }

    /// Drop a create that never committed. The row may also cover an earlier delete of the same
    /// id whose rename was never synced, so `threads/` is synced before anything is removed; a
    /// failed sync fails `open` and keeps the row and any trash.
    fn abandon_create(&self, id: &ThreadId) -> Result<()> {
        self.sync_threads_dir()?;
        let dir = self.thread_dir(id);
        if self.probe(&dir)?.is_some() {
            let trash =
                self.threads_dir()
                    .join(format!(".trash-{}-{}", id.as_str(), random_hex(8)));
            fs::rename(&dir, &trash)?;
            self.sync_threads_dir()?;
        }
        self.clear_trash(id)?;
        lock(&self.shared).index.delete(id.as_str())?;
        Ok(())
    }

    /// Seq of the first line of `goat.jsonl` (1 until the log is compacted), the end of its header,
    /// and the start offset of the line with seq `find`, if asked for and present.
    fn hot_lines(
        &self,
        dir: &Path,
        id: &ThreadId,
        find: Option<u64>,
    ) -> Result<(u64, u64, Option<u64>)> {
        let file = self.open_log_read(&dir.join(LOG_FILE))?;
        self.hot_lines_in(&file, id, find)
    }

    /// [Self::hot_lines] on a handle the caller already holds (and checked).
    fn hot_lines_in(
        &self,
        file: &File,
        id: &ThreadId,
        find: Option<u64>,
    ) -> Result<(u64, u64, Option<u64>)> {
        let len = file.metadata()?.len();
        let (_, header_end) = log::read_header(file, len).map_err(|e| tail_error(id, e))?;
        let mut first = None;
        let mut found = None;
        log::scan_forward(file, header_end, len, |start, raw| -> Result<bool> {
            let seq = line::decode(raw)
                .map_err(|detail| StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail,
                })?
                .seq();
            first.get_or_insert(seq);
            if find == Some(seq) {
                found = Some(start);
            }
            Ok(find.is_some_and(|f| seq < f))
        })?;
        let first = first.ok_or_else(|| StoreError::CorruptLog {
            thread: id.to_string(),
            detail: "goat.jsonl has no lines".into(),
        })?;
        Ok((first, header_end, found))
    }

    /// Check the sealed segments of a compacted thread against `goat.jsonl` and finish an
    /// interrupted compaction (segment renamed, hot file not yet swapped) by doing the swap.
    /// Segments that do not tile the history exactly are CorruptLog; nothing is deleted then.
    ///
    /// It runs before the tail check, so it takes its own first checked baseline (H): one handle,
    /// opened once, whose identity is read and compared with `expected` before the layout, the cut
    /// or the checkpoint is read from it; nothing else opens the path. Returns the identity the next
    /// step must match, and what a read-only store left unfinished.
    fn recover_segments(
        &self,
        dir: &Path,
        id: &ThreadId,
        expected: Option<FileId>,
    ) -> Result<(Option<FileId>, Option<String>)> {
        let path = dir.join(LOG_FILE);
        // No goat.jsonl at all: tail verification reports the missing log as before.
        if self.probe(&path)?.is_none() {
            return Ok((expected, None));
        }
        let writable = self.read_only.is_none();
        let segments = segment::list(dir, writable)?;
        let corrupt = |detail: String| StoreError::CorruptLog {
            thread: id.to_string(),
            detail,
        };
        let file = self.open_log_read(&path)?;
        // Fail closed (review R1 P1-3): see [Self::verify_tail_checked].
        let identity = if writable {
            match self.handle_identity(&file, &path) {
                Some(identity) => Some(identity),
                None => return Err(self.identity_refusal(id, dir)),
            }
        } else {
            None
        };
        if let (Some(before), Some(now)) = (expected, identity)
            && before != now
        {
            return Err(corrupt(REPLACED_OUTSIDE.into()));
        }
        let baseline = identity.or(expected);
        let (hot_first, _, _) = self.hot_lines_in(&file, id, None)?;
        match segment::check(segments, hot_first).map_err(corrupt)? {
            segment::Layout::Tiled(_) => Ok((baseline, None)),
            segment::Layout::Interrupted { pending, .. } => {
                let cut_seq = pending.last + 1;
                let (_, header_end, cut) = self.hot_lines_in(&file, id, Some(cut_seq))?;
                let Some(cut) = cut else {
                    return Err(corrupt(format!(
                        "segment {}-{} has no line at seq {cut_seq} to continue from",
                        pending.first, pending.last
                    )));
                };
                let mut is_checkpoint = false;
                log::scan_forward(
                    &file,
                    cut,
                    file.metadata()?.len(),
                    |_, raw| -> Result<bool> {
                        is_checkpoint = matches!(
                            line::decode(raw),
                            Ok(Parsed::Event(ref line)) if matches!(line.event, LogEvent::Checkpoint(_))
                        ) && line::checkpoint_is_complete(raw);
                        Ok(false)
                    },
                )?;
                if !is_checkpoint {
                    return Err(corrupt(format!(
                        "seq {cut_seq} after segment {}-{} is not a complete checkpoint",
                        pending.first, pending.last
                    )));
                }
                if !writable {
                    return Ok((
                        baseline,
                        Some(format!(
                            "interrupted compaction at seq {cut_seq} not finished: the data folder is read-only"
                        )),
                    ));
                }
                let Some(src_id) = identity else {
                    return Err(self.identity_refusal(id, dir));
                };
                let (_, new_id) =
                    self.rewrite_hot_checked(id, dir, &file, src_id, header_end, cut)?;
                Ok((Some(new_id), None))
            }
        }
    }

    /// Read a whole log and fold it: from `thread.created` at seq 1, or from the complete checkpoint a
    /// compacted log starts with. `Ok(None)` when it starts with neither.
    ///
    /// The segments step, the tail check and the fold use one chain of checked handles: the tail
    /// is verified (and repaired) on a handle compared with the segments step's baseline (or
    /// `expected`), and the fold reads that same handle.
    fn replay_folder(&self, id: &ThreadId, expected: Option<FileId>) -> Result<Option<Replayed>> {
        let dir = self.thread_dir(id);
        let (baseline, segments_note) = self.recover_segments(&dir, id, expected)?;
        let path = dir.join(LOG_FILE);
        self.logs_opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("log read")));
        }
        // Repair an incomplete tail first so a torn last write does not hide the thread.
        let checked = self.verify_tail_checked(id, &path, baseline)?;
        let file = &checked.file;
        let len = checked.tail.len;
        let (header, header_end) = log::read_header(file, len).map_err(|e| tail_error(id, e))?;
        let mut state: Option<(ThreadCard, Fold)> = None;
        let mut health = Health::Ready;
        // A compacted log starts with the checkpoint it was cut at instead of seq 1.
        let mut expected: Option<u64> = None;
        log::scan_forward(file, header_end, len, |_, bytes| -> Result<bool> {
            if bytes.is_empty() || bytes.iter().all(|&b| b == 0) {
                // verify_tail already cut a trailing incomplete fragment, so this line is interior.
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: format!(
                        "empty or zero-filled line where seq {} should be",
                        expected.unwrap_or(1)
                    ),
                });
            }
            let parsed = line::decode(bytes).map_err(|detail| StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            })?;
            if let Some(expected) = expected
                && parsed.seq() != expected
            {
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: format!("expected seq {expected}, found {}", parsed.seq()),
                });
            }
            expected = Some(parsed.seq() + 1);
            match (parsed, &mut state) {
                (Parsed::Event(line), None) => match &line.event {
                    LogEvent::Checkpoint(cp) if line::checkpoint_is_complete(bytes) => {
                        // A checkpoint from an older build can lack a derived count.
                        let (mut card, fold) = (cp.card.clone(), cp.fold.clone());
                        strip_wire_only(&mut card);
                        fold::refresh_counts(&mut card, &fold);
                        state = Some((card, fold));
                        Ok(true)
                    }
                    LogEvent::ThreadCreated(created) if line.seq == 1 => {
                        state = Some(fold::initial(
                            id,
                            created,
                            &header.epoch,
                            line.seq,
                            &line.at,
                        ));
                        Ok(true)
                    }
                    _ => Ok(false),
                },
                (Parsed::Event(line), Some((card, f))) => {
                    fold::apply(card, f, &line);
                    Ok(true)
                }
                (Parsed::Skip { seq, .. }, Some((card, _))) => {
                    card.applied_seq = seq;
                    Ok(true)
                }
                (Parsed::Unsupported { seq, v, kind }, Some(_)) => {
                    health = Health::Unsupported { seq, v, kind };
                    Ok(false)
                }
                (_, None) => Ok(false),
            }
        })?;
        let untouched = segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text));
        let identity = checked.identity.or(baseline);
        Ok(state.map(|(card, fold)| Replayed {
            card,
            fold,
            health,
            identity,
            untouched,
            tail: checked.tail,
        }))
    }

    /// Rebuild the card index from the folders. Returns whether every folder was indexed; only then
    /// is the completion marker written with the rows, so an interrupted or partial rebuild is
    /// redone at the next start. I/O errors fail `open`; corrupt folders are kept and reported.
    fn rebuild_from_folders(&self, report: &mut StartupReport) -> Result<bool> {
        let mut complete = true;
        let mut built: Vec<ThreadId> = Vec::new();
        let mut entries = self.thread_entries()?;
        entries.sort_by_key(|e| e.file_name());
        // Leftover trash means a delete renamed a folder; make those renames durable before the
        // contents go, so a power loss cannot bring back an emptied folder.
        let has_trash = entries.iter().any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".trash-"))
        });
        if has_trash && self.opts.fsync && self.read_only.is_none() {
            if self.faults().fail_delete_dir_sync {
                return Err(StoreError::Io(injected("threads directory sync")));
            }
            sync_dir(&self.threads_dir())?;
        }
        for entry in entries {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(".trash-") || name.starts_with(".restore-staging-") {
                if self.read_only.is_none() {
                    let _ = fs::remove_dir_all(entry.path());
                }
                continue;
            }
            if name.starts_with('.')
                || !entry.file_type()?.is_dir()
                || validate_thread_id(name).is_err()
            {
                continue;
            }
            let id = ThreadId::new(name);
            let mut unindexed = |detail: String| {
                complete = false;
                report.unindexed.push(Problem {
                    thread_id: id.to_string(),
                    detail,
                });
            };
            if self.faults().fail_log_reads {
                return Err(StoreError::Io(injected("log read")));
            }
            self.logs_opened
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // The segments step takes the first checked baseline; the tail is verified on a handle
            // compared with it. A refusal (identity unavailable) leaves the folder unindexed and
            // untouched; the next start tries again.
            let (baseline, segments_note) = match self.recover_segments(&entry.path(), &id, None) {
                Ok(found) => found,
                Err(StoreError::CorruptLog { detail, .. }) => {
                    unindexed(detail);
                    continue;
                }
                Err(e) => return Err(e),
            };
            let checked =
                match self.verify_tail_checked(&id, &entry.path().join(LOG_FILE), baseline) {
                    Ok(checked) => checked,
                    Err(StoreError::CorruptLog { detail, .. }) => {
                        unindexed(detail);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
            if let Some(note) =
                segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text))
            {
                report.untouched.push(Problem {
                    thread_id: id.to_string(),
                    detail: note,
                });
            }
            let identity = checked.identity.or(baseline);
            let tail = checked.tail;
            drop(checked.file);
            if let Some(repair) = &tail.repair {
                report.repaired.push(Repaired {
                    thread_id: id.to_string(),
                    repair: repair_text(repair),
                });
            }
            let cached = read_card_file(&entry.path())?.filter(|f| {
                f.card.id == id
                    && f.card.epoch == tail.epoch
                    && f.card.applied_seq <= tail.last_seq()
            });
            let mut slot = match cached {
                Some(file) => {
                    let mut slot =
                        self.new_slot(id.clone(), file.card, file.fold, Health::Unverified);
                    slot.log_file_id = identity;
                    fold::refresh_counts(&mut slot.card, &slot.fold);
                    match self.apply_tail(&mut slot, &tail) {
                        Ok(()) => slot,
                        Err(StoreError::CorruptLog { detail, .. }) => {
                            unindexed(detail);
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                None => match self.replay_folder(&id, identity) {
                    Ok(Some(replayed)) => {
                        report.refolded.push(id.to_string());
                        let mut slot = self.new_slot(
                            id.clone(),
                            replayed.card,
                            replayed.fold,
                            replayed.health,
                        );
                        slot.header_end = tail.header_end;
                        slot.len = tail.len;
                        slot.synced_len = 0;
                        slot.log_file_id = replayed.identity;
                        slot
                    }
                    Ok(None) => {
                        unindexed("no thread.created line".into());
                        continue;
                    }
                    Err(StoreError::CorruptLog { detail, .. }) => {
                        unindexed(detail);
                        continue;
                    }
                    Err(e) => return Err(e),
                },
            };
            // The tail seen here may not be durable yet: sync it before its row is stored.
            self.sync_log(&mut slot)?;
            built.push(id.clone());
            self.insert_slot(slot);
        }
        let mut writes: Vec<(ThreadCard, bool, String)> = Vec::new();
        {
            let entries: Vec<Arc<Mutex<Slot>>> = {
                let slots = self.slots.read().unwrap_or_else(|p| p.into_inner());
                built
                    .iter()
                    .filter_map(|id| slots.get(id).cloned())
                    .collect()
            };
            for slot in &entries {
                {
                    let slot = lock(slot);
                    let active = needs_startup_check(&slot.fold, &slot.card);
                    writes.push((
                        slot.card.clone(),
                        active,
                        index_doc(&slot.card, &slot.fold)?,
                    ));
                }
            }
        }
        if self.faults().stop_rebuild_before_rows {
            return Err(StoreError::Io(injected("rebuild stopped before rows")));
        }
        let refs: Vec<(&ThreadCard, bool, bool, String)> = writes
            .iter()
            .map(|(c, active, doc)| (c, *active, *active, doc.clone()))
            .collect();
        lock(&self.shared).index.finish_rebuild(&refs, complete)?;
        self.index_complete
            .store(complete, std::sync::atomic::Ordering::Relaxed);
        Ok(complete)
    }

    /// Startup recovery for a row marked dirty / creating / active.
    fn recover_startup(&self, id: &ThreadId, report: &mut StartupReport) -> Result<()> {
        let Some(slot) = self.slot(id) else {
            return Ok(());
        };
        let mut slot = lock(&slot);
        if self.probe(&slot.dir)?.is_none() {
            // Deleted (row marked dirty before the folder moved to trash) or never created.
            if self.read_only.is_some() {
                report.leave(id, "unfinished delete kept: the data folder is read-only");
                return Ok(());
            }
            drop(slot);
            self.slots
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .remove(id);
            lock(&self.shared).forget(id);
            self.finish_missing_folder_delete(id)?;
            report.removed_deleted.push(id.to_string());
            return Ok(());
        }
        // Prefer card.json when it is newer than the index row.
        if let Some(file) = read_card_file(&slot.dir)?
            && file.card.id == *id
            && file.card.epoch == slot.card.epoch
            && file.card.applied_seq > slot.card.applied_seq
        {
            let slot = &mut *slot;
            let card_seq = slot.card.card_seq;
            slot.card = file.card;
            strip_wire_only(&mut slot.card);
            slot.card.card_seq = card_seq;
            slot.fold = file.fold;
            slot.native_loaded = true;
            fold::refresh_counts(&mut slot.card, &slot.fold);
        }
        let before = slot.card.applied_seq;
        match self.verify_and_refold(&mut slot, report) {
            Ok(()) => {
                if slot.card.applied_seq != before {
                    report.refolded.push(id.to_string());
                }
                if let Health::Unsupported { seq, v, kind } = &slot.health {
                    report.unsupported.push(Problem {
                        thread_id: id.to_string(),
                        detail: format!("line {seq}: type {kind:?} v {v}"),
                    });
                }
                if needs_startup_check(&slot.fold, &slot.card)
                    && matches!(slot.health, Health::Ready)
                {
                    // Settlement appends and persists this thread right after recovery.
                    slot.stale = true;
                } else {
                    self.persist(&mut slot)?;
                }
            }
            // Refused by the write gate (a repair on a log whose identity could not be read):
            // nothing was written and nothing is known to be wrong; the thread stays unverified.
            Err(e) if is_refusal(&e) => {
                slot.health = Health::Unverified;
                report.leave(id, refusal_detail(&e));
            }
            Err(StoreError::CorruptLog { detail, .. }) => {
                slot.health = Health::Corrupt(detail.clone());
                report.corrupt.push(Problem {
                    thread_id: id.to_string(),
                    detail,
                });
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Verify the log tail (repairing an incomplete tail) and fold lines after `appliedSeq`.
    fn verify_and_refold(&self, slot: &mut Slot, report: &mut StartupReport) -> Result<()> {
        self.logs_opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("log read")));
        }
        let dir = slot.dir.clone();
        // The segments step takes the first checked baseline (compared with the identity this run
        // recorded, if any); the tail is verified on a handle compared with it.
        let (baseline, segments_note) = self.recover_segments(&dir, &slot.id, slot.log_file_id)?;
        self.restore_native(slot)?;
        let checked = self.verify_tail_checked(&slot.id, &slot.log_path(), baseline)?;
        if let Some(note) =
            segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text))
        {
            report.leave(&slot.id, note);
        }
        // From here on in this run the thread's identity is the one this check read; it never
        // goes back to None (after a restart the first checked file is trusted: lane doc,
        // "Offline replacement").
        if let Some(identity) = checked.identity.or(baseline) {
            slot.log_file_id = Some(identity);
        }
        let tail = checked.tail;
        drop(checked.file);
        if let Some(repair) = &tail.repair {
            report.repaired.push(Repaired {
                thread_id: slot.id.to_string(),
                repair: repair_text(repair),
            });
        }
        self.apply_tail(slot, &tail)
    }

    /// Put back the native agent history the index doc leaves out, from card.json when it holds
    /// exactly the row's state. Otherwise `apply_tail` replays the log (rare: card.json is written
    /// before the row, so it only lags after outside damage).
    fn restore_native(&self, slot: &mut Slot) -> Result<()> {
        if slot.native_loaded {
            return Ok(());
        }
        if let Some(file) = read_card_file(&slot.dir)?
            && file.card.id == slot.id
            && file.card.epoch == slot.card.epoch
            && file.card.applied_seq == slot.card.applied_seq
        {
            slot.fold.native_agents = file.fold.native_agents;
            slot.fold.native_agents_truncated = file.fold.native_agents_truncated;
            slot.fold.native_agents_from = file.fold.native_agents_from;
            slot.native_loaded = true;
        }
        Ok(())
    }

    fn apply_tail(&self, slot: &mut Slot, tail: &Tail) -> Result<()> {
        slot.header_end = tail.header_end;
        slot.len = tail.len;
        // What was read may not be durable yet (written by a process that crashed before syncing).
        slot.synced_len = if self.opts.fsync { 0 } else { tail.len };
        let last_seq = tail.last_seq();
        if tail.epoch != slot.card.epoch || last_seq < slot.card.applied_seq || !slot.native_loaded
        {
            // The cache does not belong to this log, or its native agent history is not at hand:
            // replay the whole log.
            match self.replay_folder(&slot.id, slot.log_file_id)? {
                Some(mut replayed) => {
                    if replayed.card.epoch == slot.card.epoch
                        && replayed.card.applied_seq >= slot.card.applied_seq
                        && slot.card.has_delivered_conversation == Some(true)
                    {
                        replayed.card.has_delivered_conversation = Some(true);
                    }
                    let card_seq = slot.card.card_seq;
                    slot.card = replayed.card;
                    slot.card.card_seq = card_seq;
                    slot.fold = replayed.fold;
                    slot.health = replayed.health;
                    slot.native_loaded = true;
                    if let Some(identity) = replayed.identity {
                        slot.log_file_id = Some(identity);
                    }
                    return Ok(());
                }
                None => {
                    return Err(StoreError::CorruptLog {
                        thread: slot.id.to_string(),
                        detail: "no thread.created line".into(),
                    });
                }
            }
        }
        if last_seq > slot.card.applied_seq {
            self.fold_after(slot)?;
        } else {
            slot.health = Health::Ready;
        }
        Ok(())
    }

    /// Fold the lines after `appliedSeq` (read backwards from the end, applied in order).
    fn fold_after(&self, slot: &mut Slot) -> Result<()> {
        // A new handle on the path: it must be the file this run checked.
        let path = slot.log_path();
        let file = self.open_log_read(&path)?;
        if self.read_only.is_none() {
            // Fail closed (review R1 P1-3): the handle must be the file this run checked.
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
        let mut after = slot.card.applied_seq;
        let mut lines: Vec<(Parsed, bool)> = Vec::new();
        let id = slot.id.to_string();
        log::scan_back(
            &file,
            slot.header_end,
            slot.len,
            |_, bytes| -> Result<bool> {
                let parsed = line::decode(bytes).map_err(|detail| StoreError::CorruptLog {
                    thread: id.clone(),
                    detail,
                })?;
                if parsed.seq() <= after {
                    return Ok(false);
                }
                let complete_checkpoint = matches!(
                    &parsed,
                    Parsed::Event(line) if matches!(line.event, LogEvent::Checkpoint(_))
                ) && line::checkpoint_is_complete(bytes);
                lines.push((parsed, complete_checkpoint));
                Ok(true)
            },
        )?;
        lines.reverse();
        slot.health = Health::Ready;
        // The cache is older than the start of a compacted log: continue from the checkpoint the
        // log now starts with (it carries the whole fold).
        if let Some((first, complete)) = lines.first()
            && first.seq() > after + 1
        {
            let (Parsed::Event(line), true) = (first, *complete) else {
                return Err(StoreError::CorruptLog {
                    thread: id,
                    detail: format!(
                        "goat.jsonl starts at seq {} without a checkpoint; the cache is at {after}",
                        first.seq()
                    ),
                });
            };
            if let LogEvent::Checkpoint(cp) = &line.event {
                let card_seq = slot.card.card_seq;
                let known_conversation = slot.card.epoch == cp.card.epoch
                    && slot.card.has_delivered_conversation == Some(true);
                slot.card = cp.card.clone();
                if known_conversation {
                    slot.card.has_delivered_conversation = Some(true);
                }
                strip_wire_only(&mut slot.card);
                slot.card.card_seq = card_seq;
                slot.fold = cp.fold.clone();
                fold::refresh_counts(&mut slot.card, &slot.fold);
                after = line.seq;
                lines.remove(0);
            }
        }
        let lines: Vec<Parsed> = lines.into_iter().map(|(parsed, _)| parsed).collect();
        for (expected, parsed) in (after + 1..).zip(lines) {
            if parsed.seq() != expected {
                return Err(StoreError::CorruptLog {
                    thread: id,
                    detail: format!("expected seq {expected}, found {}", parsed.seq()),
                });
            }
            match parsed {
                Parsed::Event(line) => fold::apply(&mut slot.card, &mut slot.fold, &line),
                Parsed::Skip { seq, .. } => slot.card.applied_seq = seq,
                Parsed::Unsupported { seq, v, kind } => {
                    slot.health = Health::Unsupported { seq, v, kind };
                    break;
                }
            }
        }
        Ok(())
    }

    fn slot(&self, id: &ThreadId) -> Option<Arc<Mutex<Slot>>> {
        self.slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
    }

    /// First touch in this process: verify the tail and catch up the card.
    fn ensure_ready(&self, slot: &mut Slot) -> Result<()> {
        if matches!(slot.health, Health::Unverified) {
            let mut scratch = StartupReport::empty();
            let before = slot.card.applied_seq;
            let checked = self.verify_and_refold(slot, &mut scratch);
            lock(&self.later_untouched).append(&mut scratch.untouched);
            match checked {
                Ok(()) => {
                    if slot.card.applied_seq != before {
                        match self.persist(slot) {
                            Ok(()) => {}
                            // The cache cannot be written through the gate now; the next flush
                            // retries. Reading the thread does not depend on it.
                            Err(e) if is_refusal(&e) => slot.stale = true,
                            Err(e) => return Err(e),
                        }
                    }
                }
                // A repair the write gate refused: nothing was written, the thread stays unverified
                // and the next touch tries again.
                Err(e) if is_refusal(&e) => return Err(e),
                Err(StoreError::CorruptLog { detail, .. }) => slot.health = Health::Corrupt(detail),
                Err(e) => return Err(e),
            }
        }
        slot.check_health()
    }

    /// Write card.json and the index row for the slot's current state, after syncing the log.
    /// The row stays dirty while a run is active. card.json is replaced atomically but not synced:
    /// startup trusts the index row, and a card.json lost to power failure is refolded on rebuild.
    fn persist(&self, slot: &mut Slot) -> Result<()> {
        self.sync_log(slot)?;
        self.write_cache(slot)
    }

    /// Durable variant of [`Self::persist`] used when committing a restore before unlinking its
    /// `.restore-intent-*` marker: syncs the log, syncs `card.json`, and commits the SQLite index
    /// row with `PRAGMA synchronous=FULL`.
    fn persist_durable(&self, slot: &mut Slot) -> Result<()> {
        self.sync_log(slot)?;
        self.write_cache_inner(slot, true)
    }

    /// Sync the log up to its current length. A failure poisons the thread: the outcome of the
    /// last write is uncertain until a reopen checks the actual tail.
    fn sync_log(&self, slot: &mut Slot) -> Result<()> {
        if !self.opts.fsync || slot.synced_len >= slot.len {
            slot.synced_len = slot.len;
            return Ok(());
        }
        // A read-only store wrote nothing and syncs nothing.
        if self.read_only.is_some() {
            return Ok(());
        }
        let open = lock(&self.writers).get((slot.log_key, slot.log_gen));
        let file = match open {
            Some(file) => Ok(file),
            // The checked append handle, so the durability claim is about the file this run
            // checked (the write gate's H).
            None if slot.log_file_id.is_some() => match self.writer(slot) {
                Ok(file) => Ok(file),
                Err(e) if is_refusal(&e) => return Err(e),
                Err(StoreError::CorruptLog { detail, thread }) if detail == REPLACED_OUTSIDE => {
                    return Err(quarantine(slot, StoreError::CorruptLog { thread, detail }));
                }
                Err(StoreError::Io(e)) => Err(e),
                Err(e) => return Err(e),
            },
            // No identity could be read in this run: an fsync writes no bytes, so it may run on
            // the path (it only makes bytes an earlier process wrote durable).
            None => log::open_append(&slot.log_path()).map(Arc::new),
        };
        let result = file.and_then(|file| self.sync_file(&file));
        match result {
            Ok(()) => {
                slot.synced_len = slot.len;
                Ok(())
            }
            Err(e) => {
                slot.health = Health::Poisoned(e.to_string());
                self.drop_writer(slot);
                Err(e.into())
            }
        }
    }

    /// Write card.json and the index row (the log must already be synced through appliedSeq).
    fn write_cache(&self, slot: &mut Slot) -> Result<()> {
        self.write_cache_inner(slot, false)
    }

    fn write_cache_inner(&self, slot: &mut Slot, durable: bool) -> Result<()> {
        // A read-only store keeps its caches in memory only (the slot stays stale).
        if self.read_only.is_some() {
            return Ok(());
        }
        if self.faults().fail_cache_writes {
            return Err(StoreError::Io(injected("card.json write")));
        }
        debug_assert!(
            slot.native_loaded,
            "cache write before native agents were restored"
        );
        // LH: card.json and the row describe the hot log; they are written only while it passes
        // the same identity check an append makes.
        self.writer(slot)?;
        let doc = card_doc(&slot.card, &slot.fold)?;
        atomic_write(
            &slot.dir.join(CARD_FILE),
            doc.as_bytes(),
            durable && self.opts.fsync,
        )?;
        let active = needs_startup_check(&slot.fold, &slot.card);
        {
            let mut shared = lock(&self.shared);
            let row = index_doc(&slot.card, &slot.fold)?;
            if durable {
                shared
                    .index
                    .upsert_durable(&[(&slot.card, active, active, row)])?;
            } else {
                shared.index.upsert(&[(&slot.card, active, active, row)])?;
            }
            // Through put, never a plain overwrite: the slot's card can be behind the held
            // one (a parent republished for a child's change keeps its slot card), so the held
            // cardSeq must not go down, the counts are derived again and the thread's summary
            // (and so its parent's counts) follows what was just cached. Only a card already in
            // the set: a create shows up at its announce.
            if shared.cards.contains_key(&slot.id) {
                let Slot { card, fold, .. } = slot;
                shared.put(card, fold, false);
            }
        }
        slot.durable_dirty = active;
        slot.stale = false;
        slot.cache_error = None;
        Ok(())
    }

    /// Create a thread folder with its log, card.json and index row. Returns the card.
    pub fn create_thread(
        &self,
        id: Option<ThreadId>,
        created: ThreadCreated,
    ) -> Result<ThreadCard> {
        self.create_thread_inner(id, created, u8::MAX)
    }

    fn create_thread_inner(
        &self,
        id: Option<ThreadId>,
        created: ThreadCreated,
        stop_after: u8,
    ) -> Result<ThreadCard> {
        let id = id.unwrap_or_else(|| ThreadId::new(new_uuid()));
        validate_new_thread_id(id.as_str())?;
        let _reservation = self.reserve_create(&id);
        self.create_reserved(id, created, stop_after)
    }

    /// Wait until no other create of `id` runs, then hold the id until the guard drops (also on
    /// panic).
    fn reserve_create(&self, id: &ThreadId) -> CreateReservation<'_> {
        let mut creating = lock(&self.creating);
        while creating.contains(id) {
            creating = self
                .creating_done
                .wait(creating)
                .unwrap_or_else(|p| p.into_inner());
        }
        creating.insert(id.clone());
        CreateReservation {
            store: self,
            id: id.clone(),
        }
    }

    fn create_reserved(
        &self,
        id: ThreadId,
        created: ThreadCreated,
        stop_after: u8,
    ) -> Result<ThreadCard> {
        if self.slot(&id).is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let dir = self.thread_dir(&id);
        if self.probe(&dir)?.is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let mut created = created;
        created.title = clamp_chars(&created.title, CARD_TITLE_MAX_CHARS);
        let size = serde_json::to_vec(&created)?.len();
        if size > BLOB_THRESHOLD_BYTES {
            return Err(StoreError::PayloadTooLarge(format!(
                "thread.created event is {size} bytes"
            )));
        }
        let created_event = LogEvent::ThreadCreated(Box::new(created.clone()));
        if let Some(field) = crate::known::event(&created_event) {
            return Err(StoreError::InvalidEvent(format!(
                "invalid or unknown value in {field}"
            )));
        }
        // 0. the volume: on one whose file ids the store cannot trust (Windows: not a local NTFS
        // or ReFS drive), or a store open read-only, nothing is created, not even the creation
        // intent.
        self.volume_refusal(&id)?;
        // 1. creation intent
        lock(&self.shared).index.mark(id.as_str(), true, true)?;
        if stop_after == 1 {
            return Err(StoreError::InvalidEvent("test stop after step 1".into()));
        }
        // 2. folder
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(StoreError::ThreadExists(id.to_string()));
            }
            Err(e) => return Err(e.into()),
        }
        if stop_after == 2 {
            return Err(StoreError::InvalidEvent("test stop after step 2".into()));
        }
        // 3. log with header + thread.created
        let epoch = Epoch::new(new_uuid());
        let at = now_rfc3339();
        let first = LogLine::new(1, at.clone(), created_event);
        let bytes = line::encode(&first)?;
        #[cfg(any(test, feature = "testing"))]
        if stop_after == 3 {
            let mut header = serde_json::to_vec(&LogHeader::new(epoch.clone()))?;
            header.truncate(header.len() / 2);
            fs::write(dir.join(LOG_FILE), header)?;
            return Err(StoreError::InvalidEvent("test stop inside step 3".into()));
        }
        // The new log's identity is read from its handle before anything is written; without one
        // the thread is not created: the empty log, the folder and the creation intent go again.
        let path = dir.join(LOG_FILE);
        let file = log::create_empty(&path)?;
        let identity = file
            .metadata()
            .ok()
            .and_then(|meta| self.file_identity(&file, &meta, &path));
        let Some(identity) = identity else {
            drop(file);
            let detail = format!("{LOG_IDENTITY_UNAVAILABLE}: {}", self.identity_hint(&dir));
            let gone = |r: std::io::Result<()>| match r {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            };
            let log_gone = if self.faults().fail_create_cleanup {
                false
            } else {
                gone(fs::remove_file(&path))
            };
            // The creation intent goes only once the empty log and its folder are gone. Otherwise
            // it stays: the next start finds a create that never committed (no first line) and
            // abandons it (StartupReport.abandoned_creates), so the id is not stuck.
            if log_gone && gone(fs::remove_dir(&dir)) {
                let _ = lock(&self.shared).index.delete(id.as_str());
            }
            return Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            });
        };
        let (header_end, len) = log::write_initial(&file, &epoch, &bytes, self.opts.fsync)?;
        drop(file);
        if self.opts.fsync {
            sync_dir(&dir)?;
            sync_dir(&self.threads_dir())?;
        }
        if stop_after == 4 {
            return Err(StoreError::InvalidEvent("test stop after step 4".into()));
        }
        // 4. card.json + row (clears the creation intent)
        let (card, fold) = fold::initial(&id, &created, &epoch, 1, &at);
        let mut slot = self.new_slot(id.clone(), card, fold, Health::Ready);
        slot.header_end = header_end;
        slot.len = len;
        slot.synced_len = len;
        // The identity of the file this store created: the first append handle must match it.
        slot.log_file_id = Some(identity);
        // Nothing is visible until the cache is written; a failure here leaves the committed log for
        // the next start to finish (creating row). The thread is installed with its lock held, so an
        // append or delete on it waits until the card is announced, and the cardSeq is assigned in
        // the same step as the announcement, so no card cursor can pass over it.
        self.persist(&mut slot)?;
        let entry = Arc::new(Mutex::new(slot));
        let mut installed = lock(&entry);
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, entry.clone());
        let pause = lock(&self.create_pause).clone();
        if let Some((reached, release)) = pause {
            reached.wait();
            release.wait();
        }
        {
            let installed = &mut *installed;
            lock(&self.shared).put(&mut installed.card, &installed.fold, true);
        }
        Ok(installed.card.clone())
    }

    /// Atomically restore a soft-deleted thread from a fully staged directory (on the same
    /// filesystem under `threads/.restore-staging-*`), preserving the original log epoch,
    /// sequence numbers, timestamps, blobs, and attachments before publishing the card.
    ///
    /// Persists a durable `.restore-intent-<id>` marker before renaming into `threads/<id>` so a
    /// crash between rename and index commit is reconciled on startup or retry, and rolls back
    /// cleanly on any post-rename error including directory sync failure.
    pub fn restore_thread_dir(&self, id: &ThreadId, staged_dir: &Path) -> Result<ThreadCard> {
        validate_new_thread_id(id.as_str())?;
        let _guard = self.reserve_create(id);
        // V: nothing is published (or cleared, or marked) on a read-only store or an unsupported
        // volume. The host checks the same before it stages anything.
        self.volume_refusal(id)?;
        if self.slot(id).is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let dir = self.thread_dir(id);
        let intent_path = self.restore_intent_path(id);
        if self.probe(&dir)?.is_some() {
            // If an earlier interrupted restore left an unindexed folder paired with a restore
            // intent marker (and no live slot/index row), clear it so retry can publish cleanly.
            if self.probe(&intent_path)?.is_some() {
                let trash = self.threads_dir().join(format!(
                    ".trash-restore-{}-{}",
                    id.as_str(),
                    new_uuid()
                ));
                fs::rename(&dir, &trash)?;
                self.sync_threads_dir()?;
                let _ = fs::remove_dir_all(&trash);
            } else {
                return Err(StoreError::ThreadExists(id.to_string()));
            }
        }
        // Verify the staged log is readable and intact, and durably sync the entire staged tree
        // (log, sealed segments, blobs, attachments, nested dirs) BEFORE publishing into threads/<id>.
        // H: the staged log's identity is read on the handle that verifies (and may repair) it;
        // without one nothing is published. The rename keeps it, so the published log must show
        // the same identity.
        let staged_log = staged_dir.join(LOG_FILE);
        let staged = self.verify_tail_checked(id, &staged_log, None)?;
        let Some(staged_id) = staged.identity else {
            return Err(self.identity_refusal(id, staged_dir));
        };
        // Windows cannot move a folder with an open file in it.
        drop(staged);
        if self.opts.fsync {
            sync_tree(staged_dir)?;
        }

        // Write a durable restore intent marker before renaming staged_dir into threads/<id>.
        atomic_write(&intent_path, id.as_str().as_bytes(), self.opts.fsync)?;
        if self.opts.fsync {
            sync_dir(&self.threads_dir())?;
        }
        if let Err(err) = fs::rename(staged_dir, &dir) {
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
            return Err(err.into());
        }

        let rollback = || {
            let trash =
                self.threads_dir()
                    .join(format!(".trash-restore-{}-{}", id.as_str(), new_uuid()));
            if fs::rename(&dir, &trash).is_ok() {
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                let _ = fs::remove_dir_all(&trash);
            } else {
                let _ = fs::remove_dir_all(&dir);
            }
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
        };

        if let Err(err) = self.sync_threads_dir() {
            rollback();
            return Err(err);
        }

        // Replayed through the gate against the staged identity: a published log that is not the
        // staged file (or whose identity cannot be read now) is rolled back.
        let replayed = match self.replay_folder(id, Some(staged_id)) {
            Ok(Some(replayed)) if replayed.identity == Some(staged_id) => replayed,
            Ok(Some(_)) => {
                rollback();
                return Err(self.identity_refusal(id, &dir));
            }
            Ok(None) => {
                rollback();
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: "restored log has no thread.created line".into(),
                });
            }
            Err(err) => {
                rollback();
                return Err(err);
            }
        };

        let mut slot = self.new_slot(id.clone(), replayed.card, replayed.fold, replayed.health);
        slot.header_end = replayed.tail.header_end;
        slot.len = replayed.tail.len;
        slot.synced_len = 0;
        slot.log_file_id = Some(staged_id);
        if let Err(err) = self.persist_durable(&mut slot) {
            rollback();
            return Err(err);
        }

        let entry = Arc::new(Mutex::new(slot));
        let mut installed = lock(&entry);
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.clone(), entry.clone());
        {
            let installed = &mut *installed;
            lock(&self.shared).put(&mut installed.card, &installed.fold, true);
        }
        let card = installed.card.clone();
        drop(installed);
        let _ = fs::remove_file(&intent_path);
        if self.opts.fsync {
            let _ = sync_dir(&self.threads_dir());
        }
        Ok(card)
    }

    /// Append events to a thread. Assigns seq and time, validates, moves large item fields to
    /// blobs, folds, writes all lines with one write, adds a checkpoint after `run.finished`, and
    /// syncs every batch before anything is published or the call returns. `item.completed` must
    /// carry a finished item (terminal status, not streaming).
    pub fn append(&self, id: &ThreadId, mut events: Vec<LogEvent>) -> Result<Appended> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        // Tool output is read through the redaction rules before the thread's lock is taken.
        blob::seal_tool_outputs(&mut events);
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        for event in &events {
            if matches!(event, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)) {
                return Err(StoreError::InvalidEvent(format!(
                    "{} lines are written by the store",
                    event.type_tag()
                )));
            }
        }
        let out = self.append_locked(&mut slot, events)?;
        let plan = self.compaction_plan(&mut slot);
        drop(slot);
        if let Some(plan) = plan {
            self.compact(&entry, plan);
        }
        Ok(out)
    }

    /// Verify a bounded `(lower, upper]` history window as a single snapshot, spanning sealed
    /// `.jsonl.zst` segments and the active `goat.jsonl` up to the verification bounds. Refuses
    /// windows exceeding the bounds or logs currently compacting: callers must treat an error as
    /// an unknown outcome. It does not establish that a previous owner's tasks have stopped.
    pub fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> Result<(ThreadCursor, Vec<Vec<u8>>)> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        self.writer(&mut slot)?;
        let upper = ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: slot.card.applied_seq,
        };
        if lower.epoch != upper.epoch || lower.seq == 0 || lower.seq > upper.seq {
            return Err(StoreError::InvalidCursor(
                "unverified recovery boundary".into(),
            ));
        }
        let lines = self.recovery_range(&slot, lower.seq)?;
        Ok((upper, lines))
    }

    /// Capture a checked epoch/head. A successful check does not fence prior owners.
    pub fn recovery_boundary(&self, id: &ThreadId) -> Result<ThreadCursor> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        self.writer(&mut slot)?;
        self.check_fresh_boundary(&slot)?;
        Ok(ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: slot.card.applied_seq,
        })
    }

    /// Append on the same checked incarnation, permitting intervening appends after the boundary.
    /// An error from the write itself may mean the commit status is unknown.
    pub fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        mut events: Vec<LogEvent>,
    ) -> Result<Appended> {
        blob::seal_tool_outputs(&mut events);
        self.append_recovery_decided(id, boundary, |_| events)?
            .ok_or_else(|| StoreError::InvalidEvent("invalid checked append batch".into()))
    }

    /// Decide from the current card and append under the same checked slot lock.
    /// Intervening appends are allowed; an empty decision writes nothing.
    /// Errors from the write itself may leave the commit status unknown.
    pub fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: impl FnOnce(&ThreadCard) -> Vec<LogEvent>,
    ) -> Result<Option<Appended>> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        // Compaction swaps the hot file under this lock and clears its writer.
        self.writer(&mut slot)?;
        self.check_fresh_boundary(&slot)?;
        if boundary.epoch != slot.card.epoch
            || boundary.seq == 0
            || boundary.seq > slot.card.applied_seq
        {
            return Err(StoreError::InvalidCursor(
                "unverified recovery boundary".into(),
            ));
        }
        let events = build(&slot.card);
        if events.is_empty() {
            return Ok(None);
        }
        if events
            .iter()
            .any(|e| matches!(e, LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_)))
        {
            return Err(StoreError::InvalidEvent(
                "invalid checked append batch".into(),
            ));
        }
        let out = self.append_locked(&mut slot, events)?;
        let plan = self.compaction_plan(&mut slot);
        drop(slot);
        if let Some(plan) = plan {
            self.compact(&entry, plan);
        }
        Ok(Some(out))
    }

    // Preserve the stronger validation previously provided for small, uncompacted logs.
    fn check_fresh_boundary(&self, slot: &Slot) -> Result<()> {
        if !slot.compacting
            && slot.card.applied_seq <= 512
            && slot.len <= 16 * 1024 * 1024
            && segment::list(&slot.dir, false)?.is_empty()
        {
            self.recovery_history(slot)?;
        } else {
            self.check_recovery_head(slot)?;
        }
        Ok(())
    }

    // Called with the slot lock held. Verifies contiguous history and returns the `(lower_seq,
    // applied_seq]` window within the 512-record / 16 MiB retained bounds, for both uncompacted
    // logs (including `applied_seq > 512`) and compacted logs with sealed `.jsonl.zst` segments.
    fn recovery_range(&self, slot: &Slot, lower_seq: u64) -> Result<Vec<Vec<u8>>> {
        use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

        const MAX_RECORDS: u64 = 512;
        const MAX_BYTES: usize = MAX_RECOVERY_LINE_BYTES;
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        if slot.compacting {
            return Err(corrupt("recovery scan cannot verify compacting history"));
        }
        if lower_seq == 0 || lower_seq > slot.card.applied_seq {
            return Err(corrupt("recovery boundary out of range"));
        }

        let window_records = slot.card.applied_seq - lower_seq;
        if window_records > MAX_RECORDS {
            return Err(corrupt("recovery scan exceeds verification bound"));
        }

        let segments = segment::list(&slot.dir, false)?;
        let file = self.check_recovery_head(slot)?;
        let metadata = file.metadata()?;
        let start = slot.header_end;
        let mut retained_bytes: usize = 0;

        // Stream the active hot file with a per-line read bound so we know `hot_first`, verify
        // every hot line is contiguous and valid, and retain only `(lower_seq, applied_seq]`.
        let mut hot_first: Option<u64> = None;
        let mut hot_count: u64 = 0;
        let mut hot_tail = Vec::new();
        {
            let mut handle = file.try_clone()?;
            handle.seek(SeekFrom::Start(start))?;
            let mut reader =
                BufReader::with_capacity(64 * 1024, handle.take(metadata.len() - start));
            let mut buf = Vec::new();
            let line_cap = (MAX_BYTES as u64).saturating_add(1);
            loop {
                buf.clear();
                let n = (&mut reader).take(line_cap).read_until(b'\n', &mut buf)?;
                if n == 0 {
                    break;
                }
                let raw = buf.strip_suffix(b"\n").unwrap_or(&buf);
                if raw.len() > MAX_BYTES || (buf.len() > MAX_BYTES && !buf.ends_with(b"\n")) {
                    return Err(corrupt("recovery scan exceeds verification bound"));
                }
                let parsed = line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
                if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                {
                    return Err(corrupt("unknown or noncontiguous recovery line"));
                }
                let seq = parsed.seq();
                let expected = match hot_first {
                    None => {
                        if seq == 0 {
                            return Err(corrupt("unknown or noncontiguous recovery line"));
                        }
                        hot_first = Some(seq);
                        seq
                    }
                    Some(first) => first
                        .checked_add(hot_count)
                        .ok_or_else(|| corrupt("unknown or noncontiguous recovery line"))?,
                };
                if seq != expected {
                    return Err(corrupt("unknown or noncontiguous recovery line"));
                }
                hot_count += 1;
                if seq > lower_seq {
                    retained_bytes = retained_bytes
                        .checked_add(raw.len() + 1)
                        .filter(|&b| b <= MAX_BYTES)
                        .ok_or_else(|| corrupt("recovery scan exceeds verification bound"))?;
                    hot_tail.push(raw.to_vec());
                }
            }
        }
        let Some(hot_first) = hot_first else {
            return Err(corrupt("recovery head mismatch"));
        };
        if hot_first.checked_add(hot_count - 1) != Some(slot.card.applied_seq) {
            return Err(corrupt("recovery head mismatch"));
        }

        // Sealed `.jsonl.zst` segments must tile `1..hot_first` cleanly in chronological order
        // (for uncompacted logs, `segments` is empty and `segment::check` verifies `hot_first == 1`).
        let tiled = match segment::check(segments, hot_first).map_err(|detail| corrupt(&detail))? {
            segment::Layout::Tiled(tiled) => tiled,
            segment::Layout::Interrupted { .. } => {
                return Err(corrupt(
                    "recovery scan cannot verify interrupted compaction layout",
                ));
            }
        };

        let mut out = Vec::with_capacity(window_records as usize);
        for seg in &tiled {
            if seg.first == 0 || seg.first > seg.last || seg.last > slot.card.applied_seq {
                return Err(corrupt("recovery segment range invalid"));
            }
            if seg.last <= lower_seq {
                continue;
            }
            let segment_corrupt = |detail: String| StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
            };
            // Segments starting after `lower_seq` retain every line in `out`, so their total
            // decompressed bytes cannot exceed the remaining retained byte budget. The single
            // boundary segment containing `lower_seq` may skip older prefix lines up to
            // `min(MAX_SEGMENT_DECOMPRESSED_BYTES, seg_declared_max)`.
            let max_total_bytes = if seg.first > lower_seq {
                MAX_BYTES.saturating_sub(retained_bytes)
            } else {
                segment_read_decompressed_cap(seg.first, seg.last)
                    .map_or(MAX_SEGMENT_DECOMPRESSED_BYTES, |cap| {
                        MAX_SEGMENT_DECOMPRESSED_BYTES.min(cap)
                    })
            };
            let mut expected = seg.first;
            segment::for_each_line_bounded(
                seg,
                Some(MAX_BYTES),
                Some(max_total_bytes),
                segment_corrupt,
                |raw| -> Result<bool> {
                    if expected > seg.last {
                        return Err(corrupt("unknown or noncontiguous recovery line"));
                    }
                    let parsed =
                        line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
                    if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                        || parsed.seq() != expected
                    {
                        return Err(corrupt("unknown or noncontiguous recovery line"));
                    }
                    if expected > lower_seq {
                        retained_bytes = retained_bytes
                            .checked_add(raw.len() + 1)
                            .filter(|&b| b <= MAX_BYTES)
                            .ok_or_else(|| corrupt("recovery scan exceeds verification bound"))?;
                        out.push(raw.to_vec());
                    }
                    expected += 1;
                    Ok(true)
                },
            )?;
            if expected != seg.last + 1 {
                return Err(corrupt("recovery segment length mismatch"));
            }
        }
        out.extend(hot_tail);
        if out.len() as u64 != window_records {
            return Err(corrupt("recovery head mismatch"));
        }
        Ok(out)
    }

    // Called with the slot lock held for small, uncompacted logs.
    fn recovery_history(&self, slot: &Slot) -> Result<Vec<Vec<u8>>> {
        const MAX_RECORDS: u64 = 512;
        const MAX_BYTES: usize = 16 * 1024 * 1024;
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        if slot.compacting || !segment::list(&slot.dir, false)?.is_empty() {
            return Err(corrupt(
                "recovery scan cannot verify compacted or compacting history",
            ));
        }
        if slot.card.applied_seq > MAX_RECORDS || slot.len > MAX_BYTES as u64 {
            return Err(corrupt("recovery scan exceeds verification bound"));
        }
        let file = self.check_recovery_head(slot)?;
        let metadata = file.metadata()?;
        let start = slot.header_end;
        let mut lines = Vec::new();
        log::scan_forward(&file, start, metadata.len(), |_, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|_| corrupt("malformed recovery line"))?;
            if !matches!(&parsed, Parsed::Event(event) if crate::known::event(&event.event).is_none())
                || parsed.seq() != lines.len() as u64 + 1
            {
                return Err(corrupt("unknown or noncontiguous recovery line"));
            }
            lines.push(raw.to_vec());
            Ok(true)
        })?;
        if lines.len() as u64 != slot.card.applied_seq {
            return Err(corrupt("recovery head mismatch"));
        }
        Ok(lines)
    }

    // The slot lock fences store writes and compaction swaps; this checks that the current
    // writer still names the expected hot file without requiring its entire history.
    #[cfg(any(unix, windows))]
    fn check_recovery_head(&self, slot: &Slot) -> Result<File> {
        let corrupt = |detail: &str| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: detail.into(),
        };
        let file = self.open_log_read(&slot.log_path())?;
        let metadata = file.metadata()?;
        if metadata.len() != slot.len {
            return Err(corrupt("recovery log length changed"));
        }
        match (
            slot.log_file_id,
            self.file_identity(&file, &metadata, &slot.log_path()),
        ) {
            (Some(before), Some(now)) if before == now => {}
            (Some(_), Some(_)) => return Err(corrupt("recovery log identity changed")),
            // Never recorded, or not readable now: fail closed.
            _ => {
                return Err(corrupt(&format!(
                    "recovery log identity unavailable: {}",
                    self.identity_hint(&slot.dir)
                )));
            }
        }
        let (header, start) = log::read_header(&file, metadata.len())
            .map_err(|_| corrupt("invalid recovery header"))?;
        if header.epoch != slot.card.epoch || start != slot.header_end {
            return Err(corrupt("recovery epoch changed"));
        }
        if metadata.len() > start {
            let mut last = [0];
            log::read_at(&file, &mut last, metadata.len() - 1)?;
            if last[0] != b'\n' {
                return Err(corrupt("unterminated recovery log"));
            }
        }
        Ok(file)
    }

    #[cfg(not(any(unix, windows)))]
    fn check_recovery_head(&self, slot: &Slot) -> Result<File> {
        Err(StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: "recovery log identity cannot be verified on this platform".into(),
        })
    }

    /// Compact when this append wrote a checkpoint (one follows every run.finished, so no run is
    /// active and the checkpoint carries the whole fold) and the hot file either passed the
    /// threshold or is past [CHECKPOINT_HEAVY_MIN_BYTES] and mostly superseded checkpoint copies
    /// (P0-02.4: a fold with 256 native agents copies ~170 KB per run).
    fn compaction_plan(&self, slot: &mut Slot) -> Option<CompactionPlan> {
        // The last checkpoint written (by this append, or by startup settlement) is the cut; it is
        // taken either way so an old one is never reused.
        let (cut_seq, cut) = slot.last_checkpoint.take()?;
        let log_id = slot.log_file_id?;
        if slot.compacting
            || !matches!(slot.health, Health::Ready)
            || slot.fold.active_run_id.is_some()
            || !compaction_due(
                slot.len.saturating_sub(slot.header_end),
                slot.hot_checkpoint_bytes,
                self.opts.compact_bytes,
            )
        {
            return None;
        }
        slot.compacting = true;
        Some(CompactionPlan {
            dir: slot.dir.clone(),
            header_end: slot.header_end,
            cut,
            cut_seq,
            checkpoint_bytes: slot.hot_checkpoint_bytes,
            log_id,
        })
    }

    /// Move the hot file's lines before the plan's checkpoint into a sealed segment, then rewrite
    /// goat.jsonl from that checkpoint. Compression runs without the thread lock (the hot file only
    /// grows past `cut`); the swap happens under it. A failure before the swap leaves everything
    /// as it was (a renamed segment is reconciled at the next start); a failed swap poisons the
    /// thread like a failed sync.
    fn compact(&self, entry: &Arc<Mutex<Slot>>, plan: CompactionPlan) {
        let done = |slot: &mut Slot| slot.compacting = false;
        let id = lock(entry).id.clone();
        let mut renamed = false;
        let log_path = plan.dir.join(LOG_FILE);
        // One source handle for the whole compaction: checked against the plan's identity before
        // anything is read from it, then used for the segment and the swap (no other open of the
        // path drives either).
        let prepared = (|| -> Result<Option<File>> {
            let src = self.open_log_read(&log_path)?;
            match self.handle_identity(&src, &log_path) {
                Some(now) if now == plan.log_id => {}
                Some(_) => {
                    return Err(StoreError::CorruptLog {
                        thread: id.to_string(),
                        detail: REPLACED_OUTSIDE.into(),
                    });
                }
                None => return Err(self.identity_refusal(&id, &plan.dir)),
            }
            let (hot_first, _, _) = self.hot_lines_in(&src, &id, None)?;
            if plan.cut_seq <= hot_first {
                return Ok(None);
            }
            // Only on a clean layout: an interrupted compaction is finished by recovery first.
            let existing = segment::list(&plan.dir, false)?;
            if !matches!(
                segment::check(existing, hot_first),
                Ok(segment::Layout::Tiled(_))
            ) {
                return Ok(None);
            }
            let pause = lock(&self.compact_pause).clone();
            if let Some((reached, release)) = pause {
                reached.wait();
                release.wait();
            }
            let last = plan.cut_seq - 1;
            let refused: std::cell::RefCell<Option<StoreError>> = std::cell::RefCell::new(None);
            if let Err(e) = segment::write(
                &plan.dir,
                hot_first,
                last,
                &src,
                plan.header_end,
                plan.cut,
                self.opts.fsync,
                &mut |file, partial| match self.handle_identity(file, partial) {
                    Some(_) => Ok(()),
                    None => {
                        *refused.borrow_mut() = Some(self.identity_refusal(&id, &plan.dir));
                        Err(std::io::Error::other("write gate refused the segment"))
                    }
                },
            ) {
                renamed = plan.dir.join(segment::file_name(hot_first, last)).exists();
                return Err(refused.into_inner().unwrap_or_else(|| e.into()));
            }
            Ok(Some(src))
        })();
        let mut slot = lock(entry);
        let src = match prepared {
            Ok(Some(src)) => src,
            Ok(None) => return done(&mut slot),
            // The hot log is not the file the plan checked: quarantined like a read that found it
            // replaced; nothing was written.
            Err(e @ StoreError::CorruptLog { .. }) if !renamed && !is_refusal(&e) => {
                let _ = quarantine(&mut slot, e);
                return done(&mut slot);
            }
            Err(e) => {
                // The segment was renamed but its directory sync failed: the layout is uncertain
                // until a reopen reconciles it (recovery finishes or redoes the swap).
                if renamed && matches!(slot.health, Health::Ready) {
                    slot.health = Health::Poisoned(format!("compaction failed after rename: {e}"));
                    self.drop_writer(&mut slot);
                }
                return done(&mut slot);
            }
        };
        if self.faults().stop_compaction_before_swap {
            return;
        }
        if !matches!(slot.health, Health::Ready) || slot.log_file_id != Some(plan.log_id) {
            // Failed meanwhile: the segment is reconciled when the thread is next opened.
            return done(&mut slot);
        }
        match self.rewrite_hot_checked(&id, &plan.dir, &src, plan.log_id, plan.header_end, plan.cut)
        {
            Ok((len, new_id)) => {
                slot.len = len;
                slot.synced_len = len;
                // The hot file is a new file now: the next handle is opened on it.
                self.drop_writer(&mut slot);
                // Its identity was read on the new file's own handle before it was written; it
                // never goes back to None in this run.
                slot.log_file_id = Some(new_id);
                slot.hints.clear();
                slot.last_checkpoint = None;
                slot.hot_checkpoint_bytes = slot
                    .hot_checkpoint_bytes
                    .saturating_sub(plan.checkpoint_bytes);
            }
            // Refused before the swap (the new file's identity unreadable): nothing changed; the
            // segment is reconciled when the thread is next opened.
            Err(e) if is_refusal(&e) => {}
            Err(e @ StoreError::CorruptLog { .. }) => {
                // The destination was found replaced right before the rename: not swapped.
                let _ = quarantine(&mut slot, e);
            }
            Err(e) => {
                slot.health = Health::Poisoned(format!("compaction swap failed: {e}"));
                self.drop_writer(&mut slot);
            }
        }
        done(&mut slot);
    }

    /// Sealed segments of a thread whose hot file starts at seq `hot_first`, oldest first. A segment
    /// left by an interrupted compaction (it overlaps the hot file) is not history yet.
    fn segments_for_read(&self, slot: &Slot, hot_first: u64) -> Result<Vec<segment::Segment>> {
        let segments = segment::list(&slot.dir, false)?;
        match segment::check(segments, hot_first) {
            Ok(segment::Layout::Tiled(tiled)) => Ok(tiled),
            Ok(segment::Layout::Interrupted { tiled, .. }) => Ok(tiled),
            Err(detail) => Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail,
            }),
        }
    }

    fn validate(
        &self,
        slot: &Slot,
        card: &ThreadCard,
        fold: &Fold,
        event: &mut LogEvent,
    ) -> Result<Option<String>> {
        let invalid = |msg: String| Err(StoreError::InvalidEvent(msg));
        if let Some(field) = crate::known::event(event) {
            return invalid(format!("invalid or unknown value in {field}"));
        }
        match event {
            // The steer send boundary: only a queued input, only into the active run.
            LogEvent::InputSteering(e) => {
                if fold.active_run_id.as_ref() != Some(&e.run_id) {
                    return invalid(format!(
                        "input.steering into {} which is not the active run",
                        e.run_id
                    ));
                }
                if !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!(
                        "input.steering for {} which is not queued",
                        e.input_id
                    ));
                }
            }
            // Engine read confirmation for an accepted steer of the active run.
            LogEvent::InputSteerRead(e) => {
                if fold.active_run_id.as_ref() != Some(&e.run_id) {
                    return invalid(format!(
                        "input.steer_read into {} which is not the active run",
                        e.run_id
                    ));
                }
                if !fold.steered_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!(
                        "input.steer_read for {} which is not an accepted steer",
                        e.input_id
                    ));
                }
            }
            LogEvent::ThreadChanged(e) => {
                if let Some(result) = &e.last_title_regeneration {
                    let matching = e
                        .title_regeneration
                        .as_ref()
                        .or(card.title_regeneration.as_ref())
                        .is_some_and(|pending| pending.request_id == result.request_id);
                    if !matching {
                        let mut other = (**e).clone();
                        other.last_title_regeneration = None;
                        if other != ThreadChanged::default() {
                            return invalid(
                                "stale title regeneration completion cannot change other fields"
                                    .into(),
                            );
                        }
                    }
                }
                if let Some(pending) = &e.title_regeneration {
                    if card.title_regeneration.is_some() {
                        return invalid("title regeneration is already pending".into());
                    }
                    if !goat2_contracts::serde_util::is_rfc3339(&pending.started_at) {
                        return invalid(
                            "title regeneration startedAt is not an RFC 3339 timestamp".into(),
                        );
                    }
                }
                if let Some(result) = &mut e.last_title_regeneration {
                    if !goat2_contracts::serde_util::is_rfc3339(&result.completed_at) {
                        return invalid(
                            "title regeneration completedAt is not an RFC 3339 timestamp".into(),
                        );
                    }
                    match result.outcome {
                        TitleRegenerationOutcome::Renamed => {
                            if e.title.is_none() || e.title_source != Some(Some(TitleSource::Auto))
                            {
                                return invalid("renamed title regeneration requires title and titleSource auto".into());
                            }
                            let pending = e
                                .title_regeneration
                                .as_ref()
                                .or(card.title_regeneration.as_ref());
                            if pending.is_none_or(|p| p.request_id != result.request_id) {
                                return invalid(
                                    "renamed title regeneration does not match pending request"
                                        .into(),
                                );
                            }
                        }
                        TitleRegenerationOutcome::Unchanged | TitleRegenerationOutcome::Failed => {
                            if e.title.is_some() {
                                return invalid(
                                    "unchanged or failed title regeneration cannot include title"
                                        .into(),
                                );
                            }
                        }
                        TitleRegenerationOutcome::Unknown(_) => {
                            return invalid("unknown title regeneration outcome".into());
                        }
                    }
                    if let Some(message) = &mut result.message {
                        *message = clamp_chars(message, NEEDS_YOU_SUMMARY_MAX_CHARS);
                    }
                }
                if e.provider_instance_id.is_some() {
                    if fold.counters.inputs != 0
                        || fold.counters.runs != 0
                        || card.engine_ref.is_some()
                    {
                        return invalid("providerInstanceId: the engine instance can change only before the thread's first input".into());
                    }
                    if e.model_selection.is_none() {
                        return invalid("providerInstanceId: requires modelSelection".into());
                    }
                    if e.model_selection.as_ref().is_some_and(|model| {
                        Some(&model.instance_id) != e.provider_instance_id.as_ref()
                    }) {
                        return invalid("providerInstanceId: providerInstanceId and modelSelection.instanceId must name the same instance".into());
                    }
                }
                if e.last_snooze_wake_at
                    .as_ref()
                    .and_then(|v| v.as_ref())
                    .is_some_and(|v| !goat2_contracts::serde_util::is_rfc3339(v))
                {
                    return invalid("lastSnoozeWakeAt is not an RFC 3339 timestamp".into());
                }
                if let Some(title) = &mut e.title {
                    *title = clamp_chars(title, CARD_TITLE_MAX_CHARS);
                }
            }
            LogEvent::InputAccepted(e) => {
                if e.text.len() > BLOB_THRESHOLD_BYTES {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "input {} text is {} bytes; the host stores large input as an attachment",
                        e.input_id,
                        e.text.len()
                    )));
                }
                if fold.queued_inputs.iter().any(|q| q.input_id == e.input_id) {
                    return invalid(format!("input {} is already queued", e.input_id));
                }
                // The resend hold is in the log; the Stop hold, the run slot and the collect
                // window are host rules the store cannot see.
                if e.starts_run
                    && fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    return invalid(format!(
                        "startsRun: input {} cannot start while a resend request is open",
                        e.input_id
                    ));
                }
            }
            LogEvent::InputChanged(e) => {
                match e.starts_run {
                    Some(true) => {
                        return invalid(format!(
                            "startsRun: true on input.changed for {} is reserved",
                            e.input_id
                        ));
                    }
                    Some(false) if !fold.starting_input_ids.contains(&e.input_id) => {
                        return invalid(format!(
                            "startsRun: false for input {} which is not starting",
                            e.input_id
                        ));
                    }
                    _ => {}
                }
                let Some(pos) = fold
                    .queued_inputs
                    .iter()
                    .position(|q| q.input_id == e.input_id)
                else {
                    return invalid(format!("input {} is not queued", e.input_id));
                };
                let _ = pos;
                if let Some(p) = e.position
                    && p as usize >= fold.queued_inputs.len()
                {
                    return invalid(format!("position {p} is outside the queue"));
                }
                if let Some(text) = &e.text
                    && text.len() > BLOB_THRESHOLD_BYTES
                {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "input {} text",
                        e.input_id
                    )));
                }
            }
            LogEvent::RunStarted(e) => {
                if let Some(active) = &fold.active_run_id {
                    return invalid(format!(
                        "run {active} is still active; cannot start {}",
                        e.run_id
                    ));
                }
            }
            // A pending steer belongs to the active run: an outcome naming another run (a stale or
            // stray answer) must not settle it, or a declined one could queue it for a second send.
            LogEvent::InputDelivered(e)
                if fold.pending_steers.iter().any(|q| q.input_id == e.input_id)
                    && fold.active_run_id.as_ref() != Some(&e.run_id) =>
            {
                return invalid(format!(
                    "input {} is a pending steer of the active run; an outcome for run {} cannot settle it",
                    e.input_id, e.run_id
                ));
            }
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Steer
                    && e.outcome == DeliveryOutcome::Declined
                    && !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                    && !fold.steered_inputs.iter().any(|q| q.input_id == e.input_id)
                    && !fold.pending_steers.iter().any(|q| q.input_id == e.input_id) =>
            {
                return invalid(format!(
                    "declined steer {} is neither queued, pending nor an accepted steer",
                    e.input_id
                ));
            }
            // A steer in its send window is settled by a steer outcome, never by a turn.
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Turn
                    && fold.pending_steers.iter().any(|q| q.input_id == e.input_id) =>
            {
                return invalid(format!(
                    "input {} is a pending steer; a turn delivery cannot settle it",
                    e.input_id
                ));
            }
            LogEvent::RunFinished(e)
                if e.stopped_by.is_some() && e.outcome != RunOutcome::Interrupted =>
            {
                return invalid("stoppedBy requires interrupted outcome".into());
            }
            LogEvent::RunFinished(e) if fold.active_run_id.as_ref() != Some(&e.run_id) => {
                return invalid(format!("run {} is not the active run", e.run_id));
            }
            LogEvent::RunAccepted(e) if fold.active_run_id.as_ref() != Some(&e.run_id) => {
                return invalid(format!("run {} is not the active run", e.run_id));
            }
            LogEvent::RequestOpened(e) => {
                e.opened_at = None;
                e.summary = clamp_chars(&e.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
                if let Some(at) = e.expires_at.as_deref()
                    && !goat2_contracts::serde_util::is_rfc3339(at)
                {
                    return invalid(format!("request {} has an invalid expiresAt", e.request_id));
                }
                // A secret request says what to ask for (and only it does): the person's answer
                // never comes back through the log.
                if (e.kind == RequestKind::Secret) != e.secret.is_some() {
                    return invalid(format!(
                        "request {} of kind {} must carry secret exactly when its kind is secret",
                        e.request_id,
                        e.kind.as_str()
                    ));
                }
                // A hand-off request says what it holds (and only it does).
                if (e.kind == RequestKind::Handoff) != e.handoff.is_some() {
                    return invalid(format!(
                        "request {} of kind {} must carry handoff exactly when its kind is handoff",
                        e.request_id,
                        e.kind.as_str()
                    ));
                }
                // A resend request holds a run's inputs: under its run's id, and opened while that run
                // is active (the store's own unknown-run request may also be repeated afterwards, as
                // the host does right after run.finished {unknown}: a no-op).
                if e.kind == RequestKind::Resend {
                    let Some(run) = e.run_id.as_ref() else {
                        return invalid(format!(
                            "resend request {} must name its run",
                            e.request_id
                        ));
                    };
                    if e.request_id != fold::resend_request_id(run) {
                        return invalid(format!(
                            "resend request for run {run} must use id resend:{run}"
                        ));
                    }
                    let already_open = fold
                        .open_requests
                        .iter()
                        .any(|r| r.request_id == e.request_id);
                    if fold.active_run_id.as_ref() != Some(run) && !already_open {
                        return invalid(format!(
                            "resend request for run {run}, which is not the active run"
                        ));
                    }
                    // A start failure's request must have the run's inputs to hold: a declined start
                    // writes the request and run.finished {failed}, not per-input declined lines
                    // (those take the inputs off the run, so the hold would be empty and "drop" would
                    // leave them queued).
                    if fold.active_run_id.as_ref() == Some(run)
                        && !already_open
                        && !fold.active_run_reached_engine
                        && fold.active_run_input_ids.is_empty()
                        && fold.steered_inputs.is_empty()
                        && fold.pending_steers.is_empty()
                    {
                        return invalid(format!(
                            "resend request for run {run}, which has no inputs left to hold"
                        ));
                    }
                }
            }
            // Once the host has opened the start-failure request, the run's inputs are held at
            // run.finished; a turn delivery outcome can no longer take them off the run.
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Turn
                    && e.outcome == DeliveryOutcome::Declined
                    && fold.active_run_id.as_ref() == Some(&e.run_id)
                    && !fold.active_run_reached_engine
                    && fold
                        .open_requests
                        .iter()
                        .any(|r| r.request_id == fold::resend_request_id(&e.run_id)) =>
            {
                return invalid(format!(
                    "run {} already has its start-failure request; a declined start writes no declined deliveries",
                    e.run_id
                ));
            }
            LogEvent::ChildStarted(e) => {
                if fold.running_child_ids.contains(&e.child_thread_id) {
                    return invalid(format!("child {} is already running", e.child_thread_id));
                }
                let shared = lock(&self.shared);
                let parent_ok = shared
                    .cards
                    .get(&e.child_thread_id)
                    .and_then(|c| c.parent.as_ref())
                    .is_some_and(|p| p.thread_id == card.id);
                if !parent_ok {
                    return invalid(format!(
                        "child {} does not exist or its parent is not {}",
                        e.child_thread_id, slot.id
                    ));
                }
            }
            LogEvent::ChildReported(e) => {
                e.summary = clamp_bytes(&e.summary, CHILD_SUMMARY_MAX_BYTES);
            }
            // G16: a started thread moves to another instance only with nothing in flight.
            LogEvent::ProviderSwitched(e) => {
                // "Started" is the same test thread.changed uses to refuse an instance change: an
                // input, a run or an engine ref (a native fork starts with one), so exactly one of
                // the two events can change a thread's instance.
                if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none()
                {
                    return invalid("provider.switched: the thread has not started; change the instance with thread.changed".into());
                }
                if e.provider_instance_id == card.engine.provider_instance_id {
                    return invalid(
                        "provider.switched: the thread is already on that instance".into(),
                    );
                }
                if e.model_selection.instance_id != e.provider_instance_id {
                    return invalid(
                        "provider.switched: modelSelection must name the new instance".into(),
                    );
                }
                if e.from_provider_instance_id != card.engine.provider_instance_id
                    || e.from_model_selection != card.engine.model_selection
                {
                    return invalid("provider.switched: from does not match the thread's current instance and model".into());
                }
                let in_flight = if fold.active_run_id.is_some() {
                    Some("a run is active")
                } else if !fold.pending_steers.is_empty() {
                    Some("a steer is pending")
                } else if !fold.starting_input_ids.is_empty() {
                    Some("an input is starting a run")
                } else if !fold.held_inputs.is_empty()
                    || fold
                        .open_requests
                        .iter()
                        .any(|r| r.kind == RequestKind::Resend)
                {
                    Some("inputs are held for resend")
                } else if fold.open_requests.iter().any(|r| {
                    // An engine request raised outside a run lives as long as the old session; a
                    // move would leave it with nothing to answer it. Agent asks are the thread's,
                    // and the host withdraws a usage limit itself. An origin from a newer build
                    // counts as the engine's.
                    r.run_id.is_none()
                        && !matches!(r.kind, RequestKind::Resend | RequestKind::UsageLimit)
                        && !matches!(r.origin, Some(RequestOrigin::Agent))
                }) {
                    Some("an engine request is open (resolve it before the move)")
                } else {
                    None
                };
                if let Some(reason) = in_flight {
                    return invalid(format!("provider.switched: {reason}"));
                }
            }
            LogEvent::ItemCompleted(item) => {
                // A handoff item reaches the log settled: `pending` is live-only.
                if let TurnItemBody::Handoff {
                    handoff_status: HandoffStatus::Pending,
                    ..
                } = &item.item.body
                {
                    return invalid(
                        "item.completed for a handoff that is still pending (ready or failed only)"
                            .into(),
                    );
                }
                // Only finished items reach the log; streaming deltas go to subscribers from
                // memory (storage.md rule 2), so a fast stream never turns into per-token syncs.
                if !item_is_finished(&item.item) {
                    return Err(StoreError::InvalidEvent(format!(
                        "item.completed for item {} that is still streaming or not finished",
                        item.item.id
                    )));
                }
                return blob::prepare_item(item);
            }
            _ => {}
        }
        Ok(None)
    }

    fn append_locked(&self, slot: &mut Slot, events: Vec<LogEvent>) -> Result<Appended> {
        let mut card = slot.card.clone();
        let mut fold_state = slot.fold.clone();
        let old_status = card.status.clone();
        let mut lines: Vec<LogLine> = Vec::new();
        let mut pending_blobs: Vec<(usize, String, String)> = Vec::new();
        let mut finished = false;
        let at = now_rfc3339();
        for mut event in events {
            let blob_text = self.validate(slot, &card, &fold_state, &mut event)?;
            if !matches!(event, LogEvent::ItemCompleted(_)) {
                let size = serde_json::to_vec(&event)?.len();
                if size > BLOB_THRESHOLD_BYTES {
                    return Err(StoreError::PayloadTooLarge(format!(
                        "{} event is {size} bytes",
                        event.type_tag()
                    )));
                }
            }
            let is_finish = matches!(event, LogEvent::RunFinished(_));
            if let (Some(text), LogEvent::ItemCompleted(item)) = (blob_text, &event) {
                pending_blobs.push((lines.len(), item.item.id.to_string(), text));
            }
            let line = LogLine::new(card.applied_seq + 1, at.clone(), event);
            fold::apply(&mut card, &mut fold_state, &line);
            lines.push(line);
            if is_finish && WRITE_CHECKPOINTS {
                let seq = card.applied_seq + 1;
                let mut snapshot = card.clone();
                strip_wire_only(&mut snapshot);
                snapshot.applied_seq = seq;
                snapshot.updated_at = at.clone();
                let line = LogLine::new(
                    seq,
                    at.clone(),
                    LogEvent::Checkpoint(Box::new(Checkpoint {
                        card: snapshot,
                        fold: fold_state.clone(),
                    })),
                );
                fold::apply(&mut card, &mut fold_state, &line);
                lines.push(line);
                finished = true;
            }
        }
        if lines.is_empty() {
            return Ok(Appended {
                lines,
                card: self.with_counts(slot.card.clone()),
                fold: slot.fold.clone(),
            });
        }
        // The write gate first (H): the hot log's identity is checked on its append handle before
        // anything is written, the dirty mark and the blobs included. The mark still comes before
        // any log byte.
        if let Err(e) = self.writer(slot) {
            self.drop_writer(slot);
            return Err(quarantine(slot, e));
        }
        // Dirty mark before the log changes.
        if !slot.durable_dirty {
            lock(&self.shared)
                .index
                .mark(slot.id.as_str(), true, false)?;
            slot.durable_dirty = true;
        }
        // Blobs before the lines that point at them.
        for (i, name, text) in pending_blobs {
            let blob_ref = blob::write_blob(&slot.dir, &name, text.as_bytes(), self.opts.fsync)?;
            if let LogEvent::ItemCompleted(item) = &mut lines[i].event {
                item.blob = Some(blob_ref);
            }
        }
        let mut bytes = Vec::new();
        let mut checkpoint_at = None;
        let mut checkpoint_bytes = 0u64;
        for line in &lines {
            let encoded = line::encode(line)?;
            if matches!(line.event, LogEvent::Checkpoint(_)) {
                checkpoint_at = Some((line.seq, slot.len + bytes.len() as u64));
                checkpoint_bytes += encoded.len() as u64;
            }
            bytes.extend_from_slice(&encoded);
        }
        // Every batch is synced before it is published or returned. A reader's cursor must never
        // pass lines a power loss could drop: startup settlement would reuse those seqs under the
        // same epoch, and the reader would resume with no reset. A failure poisons the thread and
        // nothing is published.
        if let Err(e) = self.write_log(slot, &bytes) {
            self.drop_writer(slot);
            // A log found replaced before anything was written is quarantined like one a read
            // found; any other failure leaves the write's outcome uncertain.
            if let StoreError::CorruptLog { detail, .. } = &e
                && detail == REPLACED_OUTSIDE
            {
                return Err(quarantine(slot, e));
            }
            // A handle refused because its identity could not be read wrote nothing: the outcome
            // is certain (not written) and the next append tries again.
            if let StoreError::CorruptLog { detail, .. } = &e
                && detail.starts_with(LOG_IDENTITY_UNAVAILABLE)
            {
                return Err(e);
            }
            slot.health = Health::Poisoned(e.to_string());
            return Err(e);
        }
        if checkpoint_at.is_some() {
            slot.last_checkpoint = checkpoint_at;
        }
        slot.hot_checkpoint_bytes = slot.hot_checkpoint_bytes.saturating_add(checkpoint_bytes);
        // Card writes go through outside a run, on a status change and at run end; in a run they
        // are batched until `flush`.
        let write_through =
            fold_state.active_run_id.is_none() || old_status != card.status || finished;
        let card_changed = {
            let mut a = card.clone();
            a.card_seq = slot.card.card_seq;
            a.applied_seq = slot.card.applied_seq;
            a.updated_at = slot.card.updated_at.clone();
            a != slot.card
        };
        slot.card = card;
        slot.fold = fold_state;
        {
            let slot = &mut *slot;
            lock(&self.shared).put(&mut slot.card, &slot.fold, card_changed);
        }
        if write_through {
            // The log is the source; a failed cache write keeps the row dirty and is retried.
            if let Err(e) = self.write_cache(slot) {
                slot.stale = true;
                slot.cache_error = Some(e.to_string());
            }
        } else {
            slot.stale = true;
        }
        let update = ThreadUpdate {
            lines: lines.clone(),
        };
        slot.subs.retain(|tx| tx.try_send(update.clone()).is_ok());
        Ok(Appended {
            lines,
            card: slot.card.clone(),
            fold: slot.fold.clone(),
        })
    }

    /// Append `bytes` and make them durable (group commit on Apple, see `syncgroup`).
    fn write_log(&self, slot: &mut Slot, bytes: &[u8]) -> Result<()> {
        let writer = self.writer(slot)?;
        (&*writer).write_all(bytes)?;
        slot.len += bytes.len() as u64;
        if self.opts.fsync {
            self.sync_file(&writer)?;
        }
        slot.synced_len = slot.len;
        Ok(())
    }

    /// The slot's append handle: the open one, or a new one checked against what the store wrote
    /// (length `slot.len`, and the same file as before by [file_id]). A file that does not match
    /// was replaced or truncated outside the store: CorruptLog, and nothing is appended to it.
    /// Fails closed: a handle whose identity cannot be read is refused (nothing appended, the
    /// recorded identity kept), and so is every handle of a read-only store.
    ///
    /// The identity is never taken from the append handle itself: it is recorded by the step that
    /// checked the file (create, the tail check, a restore, the compaction swap). A slot with no
    /// identity yet (its tail check could not read one) is checked again first; while no identity
    /// can be read, nothing is written.
    fn writer(&self, slot: &mut Slot) -> Result<Arc<File>> {
        self.read_only_refusal(&slot.id)?;
        let key = (slot.log_key, slot.log_gen);
        if let Some(file) = lock(&self.writers).get(key) {
            return Ok(file);
        }
        if slot.log_file_id.is_none() && matches!(slot.health, Health::Ready) {
            let mut scratch = StartupReport::empty();
            self.verify_and_refold(slot, &mut scratch)?;
        }
        let Some(expected) = slot.log_file_id else {
            return Err(self.identity_refusal(&slot.id, &slot.dir));
        };
        let path = slot.log_path();
        let file = log::open_append(&path)?;
        let meta = file.metadata()?;
        let Some(id) = self.file_identity(&file, &meta, &path) else {
            return Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: format!(
                    "{LOG_IDENTITY_UNAVAILABLE}: {}",
                    self.identity_hint(&slot.dir)
                ),
            });
        };
        if meta.len() != slot.len || id != expected {
            return Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: REPLACED_OUTSIDE.into(),
            });
        }
        let file = Arc::new(file);
        lock(&self.writers).insert(key, file.clone());
        Ok(file)
    }

    /// Never use the slot's append handle again (and close it now).
    fn drop_writer(&self, slot: &mut Slot) {
        slot.log_gen += 1;
        lock(&self.writers).forget(slot.log_key);
    }

    /// Write batched in-run card.json / index rows. The host calls this on a timer.
    pub fn flush(&self) -> Result<()> {
        let slots: Vec<_> = self
            .slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        let mut first_error = None;
        for slot in slots {
            let mut slot = lock(&slot);
            let result = match &slot.health {
                Health::Ready if slot.stale => self.persist(&mut slot),
                // A thread whose last write failed has an uncertain outcome: keep reporting it until
                // the store is reopened and the tail is checked.
                Health::Poisoned(detail) => Err(StoreError::Poisoned {
                    thread: slot.id.to_string(),
                    detail: detail.clone(),
                }),
                _ => Ok(()),
            };
            if let Err(e) = result
                && first_error.is_none()
            {
                first_error = Some(e);
            }
        }
        // A read-only store's index is never maintained (it is read as it is, or lives in memory).
        if self.read_only.is_none() {
            lock(&self.shared).index.maybe_maintain();
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Flush and release the store.
    pub fn close(self) -> Result<()> {
        let flushed = self.flush();
        if self.read_only.is_none() {
            let _ = lock(&self.shared).index.maintain();
        }
        flushed
    }

    /// The card of one thread (catching up its log tail on first touch).
    pub fn card(&self, id: &ThreadId) -> Result<Option<ThreadCard>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some(self.with_counts(slot.card.clone())))
    }

    /// Backfill `launched_by` onto a legacy top-level thread card whose `parent` and `launched_by`
    /// are both absent. Persists to `card.json` and the SQLite card index and emits
    /// `CardUpdate::Changed` without mutating the thread log (keeping log sequence numbers and
    /// fold replay deterministic). Returns `Ok(Some(card))` when updated, or `Ok(None)` when the
    /// thread is missing or already has `parent` or `launched_by`.
    pub fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: LaunchLineage,
    ) -> Result<Option<ThreadCard>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        if slot.card.parent.is_some() || slot.card.launched_by.is_some() {
            return Ok(None);
        }
        // LH before the in-memory card changes: refused writes leave the card as it was.
        self.write_gate(&mut slot)?;
        self.sync_log(&mut slot)?;
        slot.card.launched_by = Some(launched_by);
        {
            let slot = &mut *slot;
            lock(&self.shared).put(&mut slot.card, &slot.fold, true);
        }
        if let Err(e) = self.write_cache(&mut slot) {
            slot.stale = true;
            slot.cache_error = Some(e.to_string());
            return Err(e);
        }
        Ok(Some(self.with_counts(slot.card.clone())))
    }

    /// The fold of one thread (queued / held inputs, active run, open requests), caught up like
    /// `card`.
    pub fn fold(&self, id: &ThreadId) -> Result<Option<Fold>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some(slot.fold.clone()))
    }

    /// Both the card and fold of one thread read atomically under the same slot lock so
    /// `card.applied_seq` and `fold` always match the exact same log position.
    pub fn card_and_fold(&self, id: &ThreadId) -> Result<Option<(ThreadCard, Fold)>> {
        let Some(slot) = self.slot(id) else {
            return Ok(None);
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(None);
        }
        self.ensure_ready(&mut slot)?;
        Ok(Some((
            self.with_counts(slot.card.clone()),
            slot.fold.clone(),
        )))
    }

    /// This thread's incarnation: a number no other slot of this process had, fixed when the
    /// thread is created, restored or loaded, so it changes whenever the thread is deleted and
    /// created or restored again under the same id (a restore keeps the log's epoch and seqs).
    /// Readers that keep what they read of a log (the host's approval gates) check it across
    /// their read. `None` for a missing or deleted thread.
    pub fn incarnation(&self, id: &ThreadId) -> Option<u64> {
        let slot = self.slot(id)?;
        let slot = lock(&slot);
        (!slot.is_deleted()).then_some(slot.log_key)
    }

    /// Cards matching the filter, from memory (the card index), newest update first.
    pub fn find(&self, filter: &CardFilter) -> Vec<ThreadCard> {
        let shared = lock(&self.shared);
        let mut cards: Vec<ThreadCard> = shared
            .cards
            .values()
            .filter(|c| filter.matches(c))
            .cloned()
            .collect();
        cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        cards
    }

    fn cards_after_locked(shared: &Shared, after: Option<&CardCursor>) -> CardsRead {
        let cursor = CardCursor {
            remotes: Vec::new(),
            epoch: shared.epoch.clone(),
            card_seq: shared.max_card_seq(),
        };
        let reset = match after {
            None => None,
            Some(c) if c.epoch != shared.epoch => Some(ResetReason::EpochChanged),
            Some(c) if c.card_seq > shared.max_card_seq() => Some(ResetReason::InvalidCursor),
            // docs/structure/30_wire.md: no tombstones in Part 1; a cursor from before a deletion resets.
            Some(c) if c.card_seq < shared.last_deletion_seq => Some(ResetReason::ThreadMissing),
            Some(c) => {
                let mut cards: Vec<ThreadCard> = shared
                    .cards
                    .values()
                    .filter(|card| card.card_seq > c.card_seq)
                    .cloned()
                    .collect();
                cards.sort_by_key(|card| card.card_seq);
                return CardsRead {
                    reset: None,
                    cards,
                    cursor,
                };
            }
        };
        let mut cards: Vec<ThreadCard> = shared.cards.values().cloned().collect();
        cards.sort_by_key(|c| c.card_seq);
        CardsRead {
            reset,
            cards,
            cursor,
        }
    }

    /// Changed cards after the cursor, or every card with a reset reason.
    pub fn cards_after(&self, after: Option<&CardCursor>) -> CardsRead {
        Self::cards_after_locked(&lock(&self.shared), after)
    }

    /// Number of indexed cards, without copying the snapshot.
    pub fn card_count(&self) -> usize {
        lock(&self.shared).cards.len()
    }

    /// The newest `cardSeq` the store has numbered (the cursor `cards_after` would answer), read
    /// without copying the card set.
    pub fn card_head(&self) -> u64 {
        lock(&self.shared).max_card_seq()
    }

    /// `cards_after` plus a live channel registered under the same lock.
    pub fn subscribe_cards(&self, after: Option<&CardCursor>) -> (CardsRead, Receiver<CardUpdate>) {
        let mut shared = lock(&self.shared);
        let read = Self::cards_after_locked(&shared, after);
        let (tx, rx) = sync_channel(SUB_CAPACITY);
        shared.subs.push(tx);
        (read, rx)
    }

    /// Read a thread from a cursor. See the cursor contract in DESIGN.md.
    pub fn read(&self, id: &ThreadId, after: Option<&ThreadCursor>) -> Result<ThreadRead> {
        let Some(slot) = self.slot(id) else {
            return Ok(ThreadRead {
                reset: Some(ResetReason::ThreadMissing),
                snapshot: None,
                lines: Vec::new(),
                cursor: None,
            });
        };
        let mut slot = lock(&slot);
        if slot.is_deleted() {
            return Ok(ThreadRead {
                reset: Some(ResetReason::ThreadMissing),
                snapshot: None,
                lines: Vec::new(),
                cursor: None,
            });
        }
        self.ensure_ready(&mut slot)?;
        self.read_locked(&mut slot, after)
            .map_err(|e| quarantine(&mut slot, replaced_outside(id, e)))
    }

    /// `read` plus a live channel registered under the thread lock, so no line falls between the
    /// replay and the live updates. A full channel drops the subscriber; resubscribe with the last
    /// cursor.
    pub fn subscribe_thread(
        &self,
        id: &ThreadId,
        after: Option<&ThreadCursor>,
    ) -> Result<(ThreadRead, Receiver<ThreadUpdate>)> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&slot);
        self.ensure_ready(&mut slot)?;
        let read = self
            .read_locked(&mut slot, after)
            .map_err(|e| quarantine(&mut slot, replaced_outside(id, e)))?;
        let (tx, rx) = sync_channel(SUB_CAPACITY);
        slot.subs.push(tx);
        Ok((read, rx))
    }

    fn current_snapshot(&self, slot: &Slot) -> Snapshot {
        Snapshot {
            seq: slot.card.applied_seq,
            card: self.with_counts(slot.card.clone()),
            fold: slot.fold.clone(),
            from_checkpoint: false,
        }
    }

    /// A card leaving the store carries its current child counts (derived in memory, never
    /// stored with the card) and the newest cardSeq it was published at.
    fn with_counts(&self, mut card: ThreadCard) -> ThreadCard {
        let shared = lock(&self.shared);
        card.children = shared.counts_for(&card.id);
        if let Some(held) = shared.cards.get(&card.id) {
            card.card_seq = card.card_seq.max(held.card_seq);
        }
        card
    }

    /// Lines with seq > `after` while within the replay limits. `None` when over the limits.
    fn lines_after(&self, slot: &mut Slot, after: u64) -> Result<Option<Vec<LogLine>>> {
        let file = self.open_log_read(&slot.log_path())?;
        let mut out: Vec<LogLine> = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut over = false;
        let id = slot.id.to_string();
        let mut hints = Vec::new();
        let mut reached_cursor = false;
        let mut oldest = u64::MAX;
        log::scan_back(
            &file,
            slot.header_end,
            slot.len,
            |start, raw| -> Result<bool> {
                let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                    thread: id.clone(),
                    detail,
                })?;
                let seq = parsed.seq();
                if seq.is_multiple_of(HINT_EVERY) {
                    hints.push((seq, start));
                }
                if seq <= after {
                    reached_cursor = true;
                    return Ok(false);
                }
                oldest = seq;
                count += 1;
                bytes += raw.len() + 1;
                if count > REPLAY_MAX_EVENTS || bytes > REPLAY_MAX_BYTES {
                    over = true;
                    return Ok(false);
                }
                if let Parsed::Event(line) = parsed {
                    out.push(*line);
                }
                Ok(true)
            },
        )?;
        slot.hints.extend(hints);
        // A cursor older than a compacted log's first line: replay never reads sealed segments, so
        // the reader is too far behind and gets a snapshot.
        if over || (!reached_cursor && oldest > after + 1) {
            return Ok(None);
        }
        out.reverse();
        Ok(Some(out))
    }

    /// The view for a reader with no usable cursor.
    fn initial_view(&self, slot: &mut Slot) -> Result<(Option<Snapshot>, Vec<LogLine>)> {
        let file = self.open_log_read(&slot.log_path())?;
        let mut collected: Vec<LogLine> = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut checkpoint: Option<(u64, Checkpoint)> = None;
        let mut over = false;
        let id = slot.id.to_string();
        log::scan_back(&file, slot.header_end, slot.len, |_, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                thread: id.clone(),
                detail,
            })?;
            if let Parsed::Event(line) = &parsed
                && let LogEvent::Checkpoint(cp) = &line.event
                && WRITE_CHECKPOINTS
                && line::checkpoint_is_complete(raw)
            {
                checkpoint = Some((line.seq, (**cp).clone()));
                return Ok(false);
            }
            count += 1;
            bytes += raw.len() + 1;
            if count > REPLAY_MAX_EVENTS || bytes > REPLAY_MAX_BYTES {
                over = true;
                return Ok(false);
            }
            if let Parsed::Event(line) = parsed {
                collected.push(*line);
            }
            Ok(true)
        })?;
        if over {
            return Ok((Some(self.current_snapshot(slot)), Vec::new()));
        }
        collected.reverse();
        let snapshot = checkpoint.map(|(seq, cp)| {
            // A checkpoint from an older build can lack a derived count (step 3h-2 openResends).
            let mut card = cp.card;
            strip_wire_only(&mut card);
            fold::refresh_counts(&mut card, &cp.fold);
            let card = self.with_counts(card);
            Snapshot {
                seq,
                card,
                fold: cp.fold,
                from_checkpoint: true,
            }
        });
        Ok((snapshot, collected))
    }

    fn read_locked(&self, slot: &mut Slot, after: Option<&ThreadCursor>) -> Result<ThreadRead> {
        let head = slot.card.applied_seq;
        let cursor = Some(ThreadCursor {
            epoch: slot.card.epoch.clone(),
            seq: head,
        });
        let reset = match after {
            None => None,
            Some(c) if c.epoch != slot.card.epoch => Some(ResetReason::EpochChanged),
            Some(c) if c.seq > head => Some(ResetReason::InvalidCursor),
            Some(c) if c.seq == head => {
                return Ok(ThreadRead {
                    reset: None,
                    snapshot: None,
                    lines: Vec::new(),
                    cursor,
                });
            }
            Some(c) => match self.lines_after(slot, c.seq)? {
                Some(lines) => {
                    return Ok(ThreadRead {
                        reset: None,
                        snapshot: None,
                        lines,
                        cursor,
                    });
                }
                None => Some(ResetReason::TooFarBehind),
            },
        };
        let (snapshot, lines) = self.initial_view(slot)?;
        Ok(ThreadRead {
            reset,
            snapshot,
            lines,
            cursor,
        })
    }

    /// Up to `limit` lines with seq < `before`, oldest first.
    pub fn read_page(&self, id: &ThreadId, before: u64, limit: u32) -> Result<Page> {
        let page = self.read_page_sized(id, before, limit)?;
        Ok(Page {
            lines: page.lines,
            has_more: page.has_more,
            first_seq: page.first_seq,
        })
    }

    /// Up to `limit` lines with seq < `before`, oldest first, carrying each line's raw JSONL byte
    /// size (`raw.len() + 1`).
    pub fn read_page_sized(&self, id: &ThreadId, before: u64, limit: u32) -> Result<SizedPage> {
        if limit == 0 || limit > PAGE_MAX {
            return Err(StoreError::InvalidLimit(limit));
        }
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        // Quarantine the slot this read used, never a thread recreated under the same id since.
        self.read_page_sized_inner(&slot, before, limit)
            .map_err(|e| quarantine(&mut lock(&slot), replaced_outside(id, e)))
    }

    fn read_page_sized_inner(
        &self,
        slot: &Arc<Mutex<Slot>>,
        before: u64,
        limit: u32,
    ) -> Result<SizedPage> {
        let mut slot = lock(slot);
        self.ensure_ready(&mut slot)?;
        let head = slot.card.applied_seq;
        if before > head + 1 {
            return Err(StoreError::InvalidCursor(format!(
                "before {before} is past the head {head}"
            )));
        }
        // Start from the nearest known line start at or after `before`.
        let start_hint = slot
            .hints
            .range(before..)
            .next()
            .map(|(seq, offset)| (*seq, *offset));
        let end = start_hint.map(|(_, offset)| offset).unwrap_or(slot.len);
        let file = self.open_log_read(&slot.log_path())?;
        let mut out: Vec<LogLine> = Vec::new();
        let mut line_bytes: Vec<usize> = Vec::new();
        let mut first_seq = None;
        let mut page_bytes = 0usize;
        let mut taken = 0usize;
        let mut full = false;
        let mut hot_first = None;
        let id_text = slot.id.to_string();
        let mut hints = Vec::new();
        log::scan_back(&file, slot.header_end, end, |start, raw| -> Result<bool> {
            let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                thread: id_text.clone(),
                detail,
            })?;
            let seq = parsed.seq();
            hot_first = Some(seq);
            if seq.is_multiple_of(HINT_EVERY) {
                hints.push((seq, start));
            }
            if seq >= before {
                return Ok(true);
            }
            // v1 threadHistoryPaging.ts:16-21: every page also stops at 1 MiB of encoded lines.
            if taken > 0 && page_bytes + raw.len() + 1 > REPLAY_MAX_BYTES {
                full = true;
                return Ok(false);
            }
            page_bytes += raw.len() + 1;
            taken += 1;
            first_seq = Some(seq);
            if let Parsed::Event(line) = parsed {
                out.push(*line);
                line_bytes.push(raw.len() + 1);
            }
            full = taken >= limit as usize;
            Ok(!full)
        })?;
        slot.hints.extend(hints);
        // Nothing scanned because the cached offset of `before` (or a later line) is the hot file's
        // start: that line is the hot file's first.
        if hot_first.is_none()
            && let Some((seq, offset)) = start_hint
            && offset == slot.header_end
        {
            hot_first = Some(seq);
        }
        // Older lines of a compacted log are in sealed segments: page on into them, newest first.
        // Segments never change once written, so they are read after the thread lock is released.
        let segments = match hot_first.filter(|f| !full && *f > 1 && before > 1) {
            Some(hot_first) => self.segments_for_read(&slot, hot_first)?,
            None => Vec::new(),
        };
        drop(slot);
        {
            for seg in segments.iter().rev() {
                if full || seg.first >= before {
                    continue;
                }
                let budget = REPLAY_MAX_BYTES.saturating_sub(page_bytes);
                let room = limit as usize - taken;
                let mut window: std::collections::VecDeque<Vec<u8>> = Default::default();
                let mut window_bytes = 0usize;
                let mut trimmed = false;
                // Segment lines are contiguous from seg.first: a line's seq is its position, so only
                // the lines that end up on the page are decoded.
                let mut seq = seg.first;
                let max_records = seg.last.saturating_sub(seg.first).saturating_add(1);
                let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
                let mut seen_lines = 0u64;
                let segment_error = |detail: String| StoreError::CorruptLog {
                    thread: id_text.clone(),
                    detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
                };
                segment::for_each_line_bounded(
                    seg,
                    Some(MAX_RECOVERY_LINE_BYTES),
                    seg_total_cap,
                    segment_error,
                    |raw| -> Result<bool> {
                        seen_lines += 1;
                        if seen_lines > max_records {
                            return Err(segment_error(
                                "segment has more lines than declared range".into(),
                            ));
                        }
                        if seq >= before {
                            return Ok(false);
                        }
                        if seq > seg.last {
                            return Err(segment_error(format!("more lines than seq {}", seg.last)));
                        }
                        seq += 1;
                        window_bytes += raw.len() + 1;
                        window.push_back(raw.to_vec());
                        while window.len() > room
                            || (window_bytes > budget && (window.len() > 1 || taken > 0))
                        {
                            let dropped = window.pop_front().expect("window is not empty");
                            window_bytes -= dropped.len() + 1;
                            trimmed = true;
                        }
                        Ok(true)
                    },
                )?;
                if seq < before.min(seg.last + 1) {
                    return Err(segment_error(format!(
                        "ends at seq {} instead of {}",
                        seq - 1,
                        seg.last
                    )));
                }
                let newest = seq - 1;
                for (i, raw) in window.iter().rev().enumerate() {
                    let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                        thread: id_text.clone(),
                        detail,
                    })?;
                    if parsed.seq() != newest - i as u64 {
                        return Err(StoreError::CorruptLog {
                            thread: id_text.clone(),
                            detail: format!(
                                "segment {}-{}: expected seq {}, found {}",
                                seg.first,
                                seg.last,
                                newest - i as u64,
                                parsed.seq()
                            ),
                        });
                    }
                    first_seq = Some(parsed.seq());
                    if let Parsed::Event(line) = parsed {
                        out.push(*line);
                        line_bytes.push(raw.len() + 1);
                    }
                }
                taken += window.len();
                page_bytes += window_bytes;
                full = trimmed || taken >= limit as usize;
            }
        }
        out.reverse();
        line_bytes.reverse();
        Ok(SizedPage {
            has_more: first_seq.is_some_and(|s| s > 1),
            lines: out,
            line_bytes,
            first_seq,
        })
    }

    /// Raw JSON lines with seq > `after`, up to `limit`, oldest first. Works for threads this build
    /// cannot fold.
    pub fn read_raw(&self, id: &ThreadId, after: u64, limit: u32) -> Result<Vec<String>> {
        if limit == 0 || limit > PAGE_MAX {
            return Err(StoreError::InvalidLimit(limit));
        }
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        self.read_raw_inner(id, &slot, after, limit)
            .map_err(|e| quarantine(&mut lock(&slot), replaced_outside(id, e)))
    }

    fn read_raw_inner(
        &self,
        id: &ThreadId,
        slot: &Arc<Mutex<Slot>>,
        after: u64,
        limit: u32,
    ) -> Result<Vec<String>> {
        let slot = lock(slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        // Raw access works on threads with unsupported events, but not past a failed sync: those
        // bytes may not survive a power loss.
        if let Health::Poisoned(detail) = &slot.health {
            return Err(StoreError::Poisoned {
                thread: slot.id.to_string(),
                detail: detail.clone(),
            });
        }
        let file = self.open_log_read(&slot.log_path())?;
        let len = file.metadata()?.len();
        // A verified thread knows how much it wrote; a shorter file was replaced or truncated
        // outside the store, and reading it would quietly drop lines.
        let replaced =
            matches!(&slot.health, Health::Corrupt(detail) if detail.as_str() == REPLACED_OUTSIDE);
        if replaced
            || (matches!(slot.health, Health::Ready | Health::Unsupported { .. }) && len < slot.len)
        {
            return Err(StoreError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        let (_, header_end) = log::read_header(&file, len).map_err(|e| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail: tail_problem(e).unwrap_or_else(|e| e.to_string()),
        })?;
        let mut out = Vec::new();
        let mut index = 0u64;
        // A compacted log's older lines come first, from its sealed segments.
        let (hot_first, _, _) = self.hot_lines(&slot.dir, &slot.id, None)?;
        if hot_first > 1 {
            for seg in self.segments_for_read(&slot, hot_first)? {
                let max_records = seg.last.saturating_sub(seg.first).saturating_add(1);
                if index + max_records <= after {
                    index += max_records;
                    continue;
                }
                let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
                let corrupt = |detail: String| StoreError::CorruptLog {
                    thread: slot.id.to_string(),
                    detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
                };
                let mut seen_lines = 0u64;
                segment::for_each_line_bounded(
                    &seg,
                    Some(MAX_RECOVERY_LINE_BYTES),
                    seg_total_cap,
                    corrupt,
                    |raw| -> Result<bool> {
                        seen_lines += 1;
                        if seen_lines > max_records {
                            return Err(corrupt(
                                "segment has more lines than declared range".into(),
                            ));
                        }
                        index += 1;
                        if index > after {
                            out.push(String::from_utf8_lossy(raw).into_owned());
                        }
                        Ok(out.len() < limit as usize)
                    },
                )?;
                if out.len() >= limit as usize {
                    return Ok(out);
                }
                if seen_lines != max_records {
                    return Err(corrupt(format!(
                        "{seen_lines} lines instead of {max_records}"
                    )));
                }
            }
        }
        log::scan_forward(&file, header_end, len, |_, raw| -> Result<bool> {
            index += 1;
            if index > after {
                out.push(String::from_utf8_lossy(raw).into_owned());
            }
            Ok(out.len() < limit as usize)
        })?;
        Ok(out)
    }

    /// Store bytes as a blob of this thread (for attachments) and return its ref.
    pub fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> Result<BlobRef> {
        let fsync = self.opts.fsync;
        self.with_thread_write_gate(id, |dir| blob::write_blob(dir, name_hint, bytes, fsync))?
    }

    /// Run `write` on the thread's folder while this store holds the thread's lock and the thread
    /// is writable: the store is not read-only, and the hot log passes the same identity check an
    /// append makes (V + LH: on an unsupported volume, or when the identity cannot be read, it is
    /// refused). The check and the whole write happen under one hold of the lock, so no GOAT write
    /// to the thread runs in between. A refusal is the same error an append gets, and `write` is
    /// not called. This is how anything outside the store writes into a thread folder (assets,
    /// uploads, checkpoints, the terminal marker).
    ///
    /// Lock rule: `write` must not call into this store for the same thread. The thread's lock is
    /// held and is not reentrant, so such a call deadlocks.
    pub fn with_thread_write_gate<R>(
        &self,
        id: &ThreadId,
        write: impl FnOnce(&Path) -> R,
    ) -> Result<R> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        self.write_gate(&mut slot)?;
        Ok(write(&slot.dir))
    }

    /// V + LH for a write that is not an append, under the slot lock the caller holds.
    fn write_gate(&self, slot: &mut Slot) -> Result<()> {
        self.read_only_refusal(&slot.id)?;
        self.ensure_ready(slot)?;
        if let Err(e) = self.writer(slot) {
            self.drop_writer(slot);
            return Err(quarantine(slot, e));
        }
        Ok(())
    }

    /// Why no thread write can succeed in this data folder now (V): the store opened read-only, or
    /// the data folder's volume is unsupported. A caller that stages thread data before handing it
    /// to the store (a restore) checks this first, so nothing is staged on such a volume.
    pub fn write_refusal(&self) -> Option<String> {
        if let Some(problem) = &self.read_only {
            return Some(format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message));
        }
        self.volume_problem(&self.threads_dir())
            .map(|problem| format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message))
    }

    /// What the store left as it found it since `open` returned: repairs a first touch found but
    /// was not allowed to make (a read-only store, or a refused identity). `open`'s own list is in
    /// [StartupReport::untouched].
    pub fn untouched(&self) -> Vec<Problem> {
        lock(&self.later_untouched).clone()
    }

    /// Read a blob by its `BlobRef.path`.
    pub fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> Result<Vec<u8>> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let slot = lock(&slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        blob::read_blob(&slot.dir, &blob.path)
    }

    /// Read a blob with a hard byte limit and validate its recorded length.
    pub fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let slot = lock(&slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        blob::read_blob_bounded(&slot.dir, blob, max_bytes)
    }

    /// Delete a thread: its folder goes to trash, then its row is removed.
    pub fn delete_thread(&self, id: &ThreadId) -> Result<()> {
        self.delete_thread_inner(id, false).1
    }

    /// [Self::delete_thread], also answering the `cardSeq` of the card removal it published
    /// (`CardUpdate::Removed`), present whenever the thread left the index, an error reported
    /// after that included (the delete is then a fact; the error is about durability).
    pub fn delete_thread_seq(&self, id: &ThreadId) -> (Option<u64>, Result<()>) {
        self.delete_thread_inner(id, false)
    }

    fn delete_thread_inner(
        &self,
        id: &ThreadId,
        stop_after_rename: bool,
    ) -> (Option<u64>, Result<()>) {
        match self.delete_thread_rows(id, stop_after_rename) {
            Ok((seq, result)) => (seq, result),
            Err(e) => (None, Err(e)),
        }
    }

    /// The delete itself: `Err` before anything changed; `Ok((seq, result))` once the folder is
    /// renamed away (`seq` = the removal's `cardSeq` when the row was removed).
    fn delete_thread_rows(
        &self,
        id: &ThreadId,
        stop_after_rename: bool,
    ) -> Result<(Option<u64>, Result<()>)> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        // A compaction writes into the folder by path without the thread lock: let it finish, so it
        // can never write into a folder that a same-id create reuses.
        // (A short poll: one store-wide Condvar cannot wait on different slot mutexes.)
        while slot.compacting {
            drop(slot);
            std::thread::sleep(std::time::Duration::from_millis(5));
            slot = lock(&entry);
        }
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        // A read-only store removes nothing.
        self.read_only_refusal(id)?;
        let pause = lock(&self.delete_pause).clone();
        if let Some(b) = &pause {
            b[0].wait();
            b[1].wait();
        }
        lock(&self.shared).index.mark(id.as_str(), true, false)?;
        slot.durable_dirty = true;
        // Closed before the folder moves (Windows cannot move a folder with an open file in it).
        self.drop_writer(&mut slot);
        let trash = self
            .threads_dir()
            .join(format!(".trash-{}-{}", id.as_str(), random_hex(8)));
        fs::rename(&slot.dir, &trash)?;
        // From here on, anyone who was waiting for this lock must not touch the path again, and the
        // delete is a fact: the in-memory removal always completes. Durability errors after this
        // point are reported at the end; the row is already marked dirty, so a start that finds it
        // without a folder finishes the delete.
        slot.health = Health::Deleted;
        let mut first_error: Option<StoreError> = None;
        let dir_sync = if self.faults().fail_delete_dir_sync {
            Err(injected("delete dir sync"))
        } else if self.opts.fsync {
            sync_dir(&self.threads_dir())
        } else {
            Ok(())
        };
        if let Err(e) = dir_sync {
            first_error = Some(e.into());
        }
        if stop_after_rename {
            return Ok((None, first_error.map_or(Ok(()), Err)));
        }
        let removal_seq;
        {
            let mut shared = lock(&self.shared);
            // Remove the row only once the rename is durable. If the directory sync failed, a power
            // loss could undo the rename; the dirty row then lets the next start find the folder
            // again instead of hiding it behind a complete index.
            let removed = if first_error.is_some() {
                Ok(())
            } else if self.faults().fail_delete_index {
                Err(StoreError::Io(injected("delete index row")))
            } else {
                shared.index.delete(id.as_str())
            };
            if let Err(e) = removed
                && first_error.is_none()
            {
                first_error = Some(e);
            }
            shared.forget(id);
            let seq = shared.next_card_seq;
            shared.next_card_seq += 1;
            shared.last_deletion_seq = seq;
            removal_seq = seq;
            let update = CardUpdate::Removed {
                thread_id: id.clone(),
                card_seq: seq,
            };
            shared.subs.retain(|tx| tx.try_send(update.clone()).is_ok());
        }
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        if let Some(b) = &pause {
            b[2].wait();
            b[3].wait();
        }
        drop(slot);
        // Remove the contents only once the rename is durable; a power loss that undid an
        // unsynced rename must find the folder whole.
        if first_error.is_none() {
            let _ = fs::remove_dir_all(&trash);
        }
        Ok((Some(removal_seq), first_error.map_or(Ok(()), Err)))
    }

    /// The card index epoch (new for every `open`).
    pub fn index_epoch(&self) -> Epoch {
        lock(&self.shared).epoch.clone()
    }

    /// Data directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The last failed card.json / index write of a thread, while its cache is behind.
    pub fn cache_error(&self, id: &ThreadId) -> Option<String> {
        self.slot(id).and_then(|s| lock(&s).cache_error.clone())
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
mod tests {
    use super::*;

    /// ext4-inode-reuse: same device and inode is not the same file when the birth time or the
    /// inode generation differs, or when one side has a value the other lacks.
    #[test]
    fn a_reused_inode_with_another_birth_or_generation_is_another_file() {
        let id = |birth, generation| FileId::Unix {
            dev: 7,
            ino: 42,
            birth,
            generation,
        };
        let original = id(Some((100, 5)), Some(9));
        assert_eq!(original, id(Some((100, 5)), Some(9)));
        assert_ne!(original, id(Some((100, 6)), Some(9)), "new birth time");
        assert_ne!(original, id(Some((100, 5)), Some(10)), "new generation");
        assert_ne!(
            original,
            id(None, Some(9)),
            "birth time missing on one side"
        );
        assert_ne!(
            original,
            id(Some((100, 5)), None),
            "generation missing on one side"
        );
    }

    /// The parts read from a real handle stay the same across the store's own appends (so a
    /// reopened handle is accepted) and, on a file system that records them, are present.
    #[cfg(unix)]
    #[test]
    fn a_handle_identity_survives_appends() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("goat.jsonl");
        let read = || {
            let file = File::open(&path).unwrap();
            let meta = file.metadata().unwrap();
            file_id(&file, &meta, &path).unwrap()
        };
        std::fs::write(&path, b"{}\n").unwrap();
        let before = read();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{}\n").unwrap();
        f.sync_all().unwrap();
        drop(f);
        assert_eq!(before, read());
    }
    /// Coordinator rule: on Windows the data folder must be on a local NTFS or ReFS drive; any
    /// other volume is named in the refusal.
    #[test]
    fn volume_kind_names_every_unsupported_volume() {
        assert_eq!(unsupported_volume_kind(Some(false), Some("NTFS")), None);
        assert_eq!(unsupported_volume_kind(Some(false), Some("ReFS")), None);
        assert_eq!(
            unsupported_volume_kind(Some(false), Some("exFAT")).as_deref(),
            Some("an exFAT volume")
        );
        assert_eq!(
            unsupported_volume_kind(Some(false), Some("FAT32")).as_deref(),
            Some("a FAT32 volume")
        );
        assert_eq!(
            unsupported_volume_kind(Some(true), Some("NTFS")).as_deref(),
            Some("a network share")
        );
        assert_eq!(
            unsupported_volume_kind(None, Some("NTFS")).as_deref(),
            Some("a drive whose type could not be read")
        );
        assert_eq!(
            unsupported_volume_kind(Some(false), None).as_deref(),
            Some("a volume whose file system could not be read")
        );
        let message = volume_problem_message("an exFAT volume");
        assert!(message.contains("an exFAT volume"), "{message}");
        assert!(message.contains("NTFS or ReFS"), "{message}");
        assert!(message.contains("GOAT2_DATA_DIR"), "{message}");
        assert!(message.contains("--data-dir"), "{message}");
    }

    /// Review R1 P1-b / P2: the Windows identity takes FileIdInfo; the 64-bit file index only on
    /// NTFS when FileIdInfo is unsupported; anything else (ReFS, FAT, shares, a failed lookup on a
    /// volume that has FileIdInfo) has no identity, so the store fails closed.
    #[test]
    fn windows_identity_falls_back_to_the_file_index_only_on_ntfs() {
        let ntfs = || Some("NTFS".to_string());
        let refs = || Some("ReFS".to_string());
        let index = || Some((7u32, 42u64));
        assert_eq!(
            windows_identity(Ok((7, 42)), refs, index),
            Some(FileId::WinIdInfo { serial: 7, id: 42 })
        );
        assert_eq!(
            windows_identity(Ok((7, 42)), ntfs, index),
            Some(FileId::WinIdInfo { serial: 7, id: 42 })
        );
        // Review R2 P2: ids are trusted only on NTFS and ReFS, even when FileIdInfo answers.
        for other in ["FAT32", "FAT", "exFAT", "CSVFS", "ntfs", ""] {
            assert_eq!(
                windows_identity(Ok((7, 42)), || Some(other.to_string()), index),
                None,
                "{other}"
            );
            assert_eq!(
                windows_identity(
                    Err(FileIdInfoError::Unsupported),
                    || Some(other.to_string()),
                    index
                ),
                None,
                "{other}"
            );
        }
        assert_eq!(windows_identity(Ok((7, 42)), || None, index), None);
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Failed), refs, index),
            None
        );
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Unsupported), ntfs, index),
            Some(FileId::WinNtfsIndex {
                serial: 7,
                index: 42
            })
        );
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Unsupported), refs, index),
            None
        );
        assert_eq!(
            windows_identity(
                Err(FileIdInfoError::Unsupported),
                || Some("FAT32".to_string()),
                index
            ),
            None
        );
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Unsupported), || None, index),
            None
        );
        // A failure on a volume that implements FileIdInfo never switches to the index.
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Failed), ntfs, index),
            None
        );
        assert_eq!(
            windows_identity(Err(FileIdInfoError::Unsupported), ntfs, || None),
            None
        );
        // Schemes never compare equal, even with the same numbers.
        assert_ne!(
            FileId::WinIdInfo { serial: 7, id: 42 },
            FileId::WinNtfsIndex {
                serial: 7,
                index: 42
            }
        );
    }

    #[test]
    fn segment_read_decompressed_cap_scales_with_declared_record_count() {
        assert_eq!(
            segment_read_decompressed_cap(1, 1),
            Some(MAX_RECOVERY_LINE_BYTES)
        );
        assert_eq!(
            segment_read_decompressed_cap(42, 42),
            Some(MAX_RECOVERY_LINE_BYTES)
        );
        assert_eq!(
            segment_read_decompressed_cap(1, 10),
            Some(10 * MAX_RECOVERY_LINE_BYTES)
        );
        assert!(
            segment_read_decompressed_cap(1, 10).unwrap() > MAX_SEGMENT_DECOMPRESSED_BYTES,
            "10-line segment cap must exceed the 128 MiB recovery boundary cap"
        );
        assert_eq!(
            segment_read_decompressed_cap(101, 200),
            Some(100 * MAX_RECOVERY_LINE_BYTES)
        );
    }

    fn test_created(title: &str) -> ThreadCreated {
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: title.into(),
            project_id: Some(ProjectId::new("proj-1")),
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
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("codex"),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/work".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        }
    }

    fn copy_dir_for_test(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_for_test(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    #[test]
    fn restore_dir_sync_error_rolls_back_and_allows_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
        let id = ThreadId::new("thr-restore-sync-rollback");
        let original = store
            .create_thread(Some(id.clone()), test_created("Before delete"))
            .unwrap();

        let backup = tmp.path().join("backup-thread");
        copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
        store.delete_thread(&id).unwrap();
        assert!(store.card(&id).unwrap().is_none());

        // Inject directory sync failure right after rename into threads/<id>.
        let staged1 = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_STAGING_PREFIX}attempt1"));
        copy_dir_for_test(&backup, &staged1);
        testing::set_faults(
            &store,
            Faults {
                fail_delete_dir_sync: true,
                ..Faults::default()
            },
        );
        let err = store.restore_thread_dir(&id, &staged1).unwrap_err();
        assert!(err.to_string().contains("threads directory sync"), "{err}");
        assert!(
            store.card(&id).unwrap().is_none(),
            "failed restore must not publish card"
        );
        assert!(
            !tmp.path().join(THREADS_DIR).join(id.as_str()).exists(),
            "dir-sync error after rename must roll back threads/<id>"
        );
        assert!(
            !store.restore_intent_path(&id).exists(),
            "dir-sync rollback must remove .restore-intent marker"
        );

        // Clearing the fault and retrying succeeds cleanly and preserves original epoch.
        testing::set_faults(&store, Faults::default());
        let staged2 = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_STAGING_PREFIX}attempt2"));
        copy_dir_for_test(&backup, &staged2);
        let restored = store.restore_thread_dir(&id, &staged2).unwrap();
        assert_eq!(restored.epoch, original.epoch);
        assert_eq!(restored.title, "Before delete");
        assert!(!store.restore_intent_path(&id).exists());
    }

    #[test]
    fn startup_reconciles_interrupted_restore_intent_without_index_rebuild() {
        let tmp = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
        let id = ThreadId::new("thr-restore-crash-mid-index");
        let original = store
            .create_thread(Some(id.clone()), test_created("Crash Window Thread"))
            .unwrap();

        let backup = tmp.path().join("backup-thread");
        copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
        store.delete_thread(&id).unwrap();
        drop(store);

        // Simulate a crash right after rename(staged, threads/<id>) and before cards.sqlite upsert:
        // threads/<id> and .restore-intent-<id> exist on disk, while cards.sqlite has no row.
        let thread_dir = tmp.path().join(THREADS_DIR).join(id.as_str());
        copy_dir_for_test(&backup, &thread_dir);
        let intent_path = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()));
        fs::write(&intent_path, id.as_str()).unwrap();
        let leftover_staging = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_STAGING_PREFIX}stale"));
        fs::create_dir_all(&leftover_staging).unwrap();

        // Normal startup (IndexOutcome::Loaded) must reconcile the intent into cards.sqlite.
        let (reopened, report) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
        assert!(
            matches!(report.index, IndexOutcome::Loaded),
            "reconcile must happen on normal startup load, got {:?}",
            report.index
        );
        let card = reopened
            .card(&id)
            .unwrap()
            .expect("normal startup must index thread from restore intent");
        assert_eq!(card.epoch, original.epoch);
        assert_eq!(card.title, "Crash Window Thread");
        assert!(
            !intent_path.exists(),
            "restore intent marker must be cleaned after reconciliation"
        );
        assert!(
            !leftover_staging.exists(),
            "normal startup sweep must remove leftover .restore-staging-* directories"
        );
    }

    #[test]
    fn restore_syncs_log_and_keeps_intent_until_durable_index_commit_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
        let id = ThreadId::new("thr-restore-durable-sync");
        let original = store
            .create_thread(Some(id.clone()), test_created("Durable Restore Thread"))
            .unwrap();

        let backup = tmp.path().join("backup-thread");
        copy_dir_for_test(&tmp.path().join(THREADS_DIR).join(id.as_str()), &backup);
        // Include a nested blobs file so sync_tree exercises nested files + dirs.
        fs::create_dir_all(backup.join("blobs")).unwrap();
        fs::write(backup.join("blobs").join("payload.bin"), b"durable-blob").unwrap();
        store.delete_thread(&id).unwrap();

        // 1. Live restore must NOT skip sync_log by pre-setting synced_len = tail.len:
        //    injecting fail_log_syncs must fail and roll back cleanly.
        let staged = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_STAGING_PREFIX}log-sync-fail"));
        copy_dir_for_test(&backup, &staged);
        testing::set_faults(
            &store,
            Faults {
                fail_log_syncs: true,
                ..Faults::default()
            },
        );
        let err = store.restore_thread_dir(&id, &staged).unwrap_err();
        assert!(err.to_string().contains("log sync"), "{err}");
        assert!(store.card(&id).unwrap().is_none());
        assert!(!tmp.path().join(THREADS_DIR).join(id.as_str()).exists());
        assert!(!store.restore_intent_path(&id).exists());
        testing::set_faults(&store, Faults::default());
        drop(store);

        // 2. Startup reconciliation must NOT unlink .restore-intent-<id> when persist_durable fails.
        let thread_dir = tmp.path().join(THREADS_DIR).join(id.as_str());
        copy_dir_for_test(&backup, &thread_dir);
        let intent_path = tmp
            .path()
            .join(THREADS_DIR)
            .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()));
        fs::write(&intent_path, id.as_str()).unwrap();

        let mut fail_opts = StoreOptions::default();
        fail_opts.faults.fail_cache_writes = true;
        assert!(Store::open(tmp.path(), fail_opts).is_err());
        assert!(
            intent_path.exists(),
            "intent marker must survive failed durable index commit on startup"
        );

        // 3. Subsequent clean open reconciles durably and removes intent marker.
        let (reopened, report) = Store::open(tmp.path(), StoreOptions::default()).unwrap();
        assert!(matches!(report.index, IndexOutcome::Loaded));
        let card = reopened.card(&id).unwrap().expect("reconciled thread");
        assert_eq!(card.epoch, original.epoch);
        assert!(!intent_path.exists());
        assert!(
            tmp.path()
                .join(THREADS_DIR)
                .join(id.as_str())
                .join("blobs")
                .join("payload.bin")
                .is_file()
        );
    }
}
