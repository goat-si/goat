//! Thread-safe host service owning [`goat2_memory::MemoryStore`], `spawn_blocking` execution,
//! 500ms-debounced status broadcasting, and periodic / post-ACK GC.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::limits::MEMORY_STATUS_DEBOUNCE_MS;
use goat2_contracts::{
    BotNoteSearchResult, ChannelListBotNotesResult, MemoryAccessCeiling, MemoryCompactResult,
    MemoryDreamReport, MemoryDreamStatus, MemoryEditResult, MemoryEffectivePromptPreview,
    MemoryEpisodicRetention, MemoryFileDocument, MemoryFileEntry, MemoryForgetResult,
    MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind, MemoryOpKind,
    MemoryPendingL1ActionResult, MemoryPendingL1Approval, MemoryRebuildIndexResult,
    MemoryRememberResult, MemoryRevertResult, MemorySearchResult, MemorySemanticStatus,
    MemorySnapshotFile, MemorySourceResult, MemoryStatusSnapshot, MemorySyncOp,
    MemorySyncPeerState, MemoryTombstonePurgeProgress, MemoryVersionVector, ThreadId,
    TurnMemoryReceipt,
};
use goat2_memory::io::resolve_page_id;
use goat2_memory::paths::{resolve_no_symlinks, sanitize_slug};
use goat2_memory::search::{HybridSearchV2Request, HybridSearchV2Result};
use goat2_memory::{
    ApplyBatchOutcome, EditRequest, ForgetRequest, GcOutcome, MemoryError, MemorySnapshotChunkData,
    MemoryStore, RememberRequest, SearchRequest, WriteV2Options,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

use super::access::LaunchMemoryCeiling;
use super::bot_notes::{BotNotesError, UnifiedBotNotesStore};
use super::dream::{
    DreamConfig, DreamRecoverySummary, DreamScheduleConfig, DreamSchedulerHandle, DreamStage,
    DreamThreadInput, DreamTurnSource, MemoryDreamEngine, TransactionalDreamOptions,
    TransactionalDreamResult, spawn_dream_scheduler, spawn_transactional_dream_scheduler,
};
use super::extract::{
    EXTRACTOR_QUEUE_CAPACITY, EpisodicExtractor, EpisodicLlmExtractor, ExtractionOutcome,
    TurnDigest,
};
use super::model_manager::BekkoModelManager;
use super::receipts::TurnMemoryReceiptStore;
use super::search_embed::{PrecomputedQueryEmbedder, precompute_query_vectors};
use super::watcher::{
    ExternalMemoryChange, MemoryWatcherConfig, MemoryWatcherHandle, spawn_memory_watcher,
};

mod background;
mod dreams;
mod external;
pub use external::{ExternalState, external_search_applies};
mod notes;
mod policy;
mod pressure;
mod semantic;
mod store_ops;
mod sync;
mod thread_purge;

use policy::*;
use sync::*;

/// Periodic GC interval for sync journal cleanup and incremental SQLite vacuum.
const PERIODIC_GC_INTERVAL: Duration = Duration::from_secs(60);
/// When the session and receipt sidecars of idle threads are first swept after a start, and how
/// often after that ([super::sidecar_gc]).
const SIDECAR_SWEEP_DELAY: Duration = Duration::from_secs(10 * 60);
const SIDECAR_SWEEP_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Relative path of the per-device tombstone purge ACK tracker.
const TOMBSTONE_ACKS_REL_PATH: &str = ".sync/tombstone_acks.json";
/// Idle reaper poll interval for the Bekko idle auto-unload.
const BEKKO_IDLE_REAPER_INTERVAL: Duration = Duration::from_secs(30);
/// Maximum tombstones retained in `.sync/tombstone_acks.json` (pending tombstones are prioritized
/// and oldest fully-acked tombstones are pruned above this cap).
const MAX_TRACKED_TOMBSTONES: usize = 64;
/// Maximum tombstone purge-progress entries serialized inside each `MemoryStatusSnapshot` frame.
const MAX_WIRE_TOMBSTONE_PURGE_PROGRESS: usize = 32;

/// Per-device purge progress for one permanent forget tombstone (`N/M devices`).
pub type TombstonePurgeProgress = MemoryTombstonePurgeProgress;

/// Returns current Unix timestamp in milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Trigger sent to `memory/links.rs` when the user or a local write asks for immediate sync.
#[derive(Debug, Clone)]
pub enum SyncTrigger {
    /// Sync all eligible bound peers (or a specific peer `device_id`).
    SyncNow {
        device_id: Option<String>,
        origin: SyncOrigin,
    },
    /// A local synced write/forget occurred; notify connected peer sessions immediately.
    LocalWrite,
    /// The Pen node opened a memory session to this host, so its Memory Sync is on.
    PeerSession { node_id: String },
}

/// Who asked for a sync. Only a person ends the wait of a peer whose rounds failed or that refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOrigin {
    /// Sync now, or turning Memory Sync on.
    Person,
    /// A connection, a ready mesh, or the dream engine.
    Automatic,
}

/// A memory policy change refused (P0-01.8); nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyChangeRefused {
    /// A provider write that carries memory did not finish within [SEND_FENCE_PAUSE_BOUND].
    SendFenceBusy,
    /// The durable revocation of the thread's frozen session memory could not be recorded.
    NotRecorded(String),
}

impl std::fmt::Display for PolicyChangeRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SendFenceBusy => SendFenceBusy.fmt(f),
            Self::NotRecorded(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for PolicyChangeRefused {}

/// A memory policy change refused because a provider write that carries memory did not finish
/// within [SEND_FENCE_PAUSE_BOUND] (P0-01.8); nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendFenceBusy;

impl std::fmt::Display for SendFenceBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a provider write that carries memory is still in progress; try again")
    }
}

impl std::error::Error for SendFenceBusy {}

/// How long a memory-off change waits for provider writes that carry memory to finish
/// ([MemoryService::send_fence_pause]).
pub const SEND_FENCE_PAUSE_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

/// One member write (or part retirement) of [MemoryService::write_family_v2]: applied only while
/// the file still hashes to `base_sha256` (an empty/missing file hashes like `""`); a file already
/// at `new_sha256` is skipped.
#[derive(Debug, Clone)]
pub struct FamilyWrite {
    pub req: EditRequest,
    pub base_sha256: String,
    pub new_sha256: String,
    /// Non-tombstoned `## History` entries to durably append to `.archive/<path>` under the store
    /// lock (re-checking live tombstones fail-closed) immediately before mutating/retiring this file.
    pub archive_entries: Vec<Vec<String>>,
    /// When `true` (strictly restricted to `FamilyMember::Part(_)` pages), atomically retires this
    /// emptied redundant part page (pinning its pre-image in `.history/`, removing from disk, FTS,
    /// vectors, and emitting a Pen 2 `Delete` op) after every earlier write in the family settles.
    pub retire: bool,
}

/// Outcome of one member of [MemoryService::write_family_v2].
#[derive(Debug, Clone)]
pub enum FamilyWriteOutcome {
    Written(MemoryEditResult),
    Retired {
        page_id: String,
        before_revision: String,
        unified_diff: String,
        facts_removed: u32,
    },
    AlreadyWritten,
}

/// Takes the time spent waiting for the embedder out of a request's budget (at least 1 ms).
fn shrink_budget(
    mut req: HybridSearchV2Request,
    budget: Duration,
    waited: Duration,
) -> HybridSearchV2Request {
    if !waited.is_zero() {
        let left = budget.saturating_sub(waited).as_millis().max(1);
        req.time_budget_ms = Some(u64::try_from(left).unwrap_or(u64::MAX));
    }
    req
}

fn current_sha(s: &MemoryStore, path: &str) -> Result<String, MemoryError> {
    let current = match s.read_file(path, false) {
        Ok(doc) => doc.content,
        Err(MemoryError::NotFound { .. }) => String::new(),
        Err(e) => return Err(e),
    };
    Ok(goat2_memory::io::sha256_hex(current.as_bytes()))
}

/// Body of [MemoryService::write_family_v2] (run under the store lock). Every member's hash is
/// checked before the first write; then, right before each further write or part retirement, every
/// member this call already wrote (or found written) is re-read from disk and must still hold
/// exactly its new content. An external editor that changed a receiver after it was written
/// therefore stops the family before any member losing lines or retiring is mutated.
///
/// `after_write(path, is_removed)` runs after each successful write (`false`) or retirement (`true`).
pub(crate) fn apply_family_writes(
    s: &mut MemoryStore,
    writes: Vec<FamilyWrite>,
    opts: &WriteV2Options,
    mut after_write: impl FnMut(&str, bool),
) -> Result<Vec<Result<FamilyWriteOutcome, MemoryError>>, MemoryError> {
    let conflict = |path: &str| MemoryError::Conflict {
        current_revision: path.to_owned(),
        current_content: String::new(),
    };
    let live_tombstones = goat2_memory::forget::read_tombstones(s.root())?;
    let mut already = Vec::with_capacity(writes.len());
    for w in &writes {
        if w.retire {
            let is_part = goat2_memory::parts::parse_member_path(&w.req.path)
                .is_some_and(|m| matches!(m.member, goat2_memory::parts::FamilyMember::Part(_)));
            if !is_part {
                return Err(MemoryError::InvalidRequest(format!(
                    "only page-family part pages may be retired: {}",
                    w.req.path
                )));
            }
        }
        let sha = current_sha(s, &w.req.path)?;
        if sha == w.new_sha256 {
            already.push(true);
        } else if sha == w.base_sha256 {
            // Re-check live tombstones under the store lock before any write lands so a
            // concurrent local or remote `forget` can never be resurrected by a racing commit or
            // crash recovery replay.
            if !w.retire
                && !live_tombstones.is_empty()
                && w.req.content.lines().any(|line| {
                    live_tombstones.iter().any(|ts| {
                        if let Some(ref tp) = ts.path
                            && !goat2_memory::parts::same_page_family(&w.req.path, tp)
                        {
                            return false;
                        }
                        ts.matches_item(None, None, None, line)
                    })
                })
            {
                return Err(MemoryError::InvalidRequest(format!(
                    "refused to resurrect forgotten tombstone in {}",
                    w.req.path
                )));
            }
            already.push(false);
        } else {
            return Err(conflict(&w.req.path));
        }
    }
    let mut results = Vec::with_capacity(writes.len());
    let mut settled: Vec<(String, String)> = Vec::new();
    for (w, done) in writes.into_iter().zip(already) {
        for (path, sha) in &settled {
            if current_sha(s, path)? != *sha {
                results.push(Err(conflict(path)));
                return Ok(results);
            }
        }
        let path = w.req.path.clone();
        if done {
            if !w.archive_entries.is_empty() {
                let _ = s.archive_history_entries(&path, &w.archive_entries)?;
            }
            results.push(Ok(FamilyWriteOutcome::AlreadyWritten));
            settled.push((path, w.new_sha256));
            continue;
        }
        if current_sha(s, &path)? != w.base_sha256 {
            results.push(Err(conflict(&path)));
            return Ok(results);
        }
        // Durably archive rotated/trimmed `## History` entries under the store lock (re-checking
        // live tombstones fail-closed) BEFORE mutating or retiring the live file.
        if !w.archive_entries.is_empty()
            && let Err(e) = s.archive_history_entries(&path, &w.archive_entries)
        {
            results.push(Err(e));
            break;
        }
        if w.retire {
            match s.retire_part_file_for_dream(&path, &w.req.actor) {
                Ok((page_id, before_revision, computed)) => {
                    after_write(&path, true);
                    results.push(Ok(FamilyWriteOutcome::Retired {
                        page_id,
                        before_revision,
                        unified_diff: computed.unified_diff,
                        facts_removed: computed.facts_removed,
                    }));
                    settled.push((path, w.new_sha256));
                }
                Err(e) => {
                    results.push(Err(e));
                    break;
                }
            }
            continue;
        }
        match s.write_file_v2(w.req, opts.clone()) {
            Ok((res, _)) => {
                after_write(&path, false);
                results.push(Ok(FamilyWriteOutcome::Written(res)));
                settled.push((path, w.new_sha256));
            }
            Err(e) => {
                results.push(Err(e));
                break;
            }
        }
    }
    Ok(results)
}

/// Host-wide memory service shared by MCP handlers, UI WebSocket commands, session context
/// injection, `/mesh/memory` peer streams, outbound Pen 2 memory sync links, dreaming
/// consolidation, per-turn memory receipts, and unified bot-notes search.
pub struct MemoryService {
    data_dir: PathBuf,
    memory_root: PathBuf,
    device_id: String,
    store: Arc<Mutex<MemoryStore>>,
    receipts: Arc<TurnMemoryReceiptStore>,
    bot_notes: Arc<UnifiedBotNotesStore>,
    dream: Arc<MemoryDreamEngine>,
    model_manager: Arc<BekkoModelManager>,
    /// The store's default search time budget, read once so a search can bound its embedder wait
    /// before it takes the store lock.
    search_time_budget_ms: u64,
    extractor: Mutex<Option<EpisodicExtractor>>,
    episodic_llm: Arc<std::sync::RwLock<Option<Arc<dyn EpisodicLlmExtractor>>>>,
    watcher: Mutex<Option<Arc<MemoryWatcherHandle>>>,
    dream_scheduler: Mutex<Option<DreamSchedulerHandle>>,
    peer_access: Mutex<Option<Arc<crate::ws::peer::PeerAccess>>>,
    tombstone_ack_lock: Mutex<()>,
    /// Memory v3 external read-only folders: registry lock and running index passes.
    external: Arc<ExternalState>,
    enabled: AtomicBool,
    /// P0-01.8 (v1 #3973): bumped on every turn-off of memory (also one that finds it already
    /// off: the host setting and this service are updated separately, so concurrent changes can
    /// leave them apart), after the change is stored. Host-wide; a thread's ceiling changes move
    /// only that thread's version ([Self::ceiling_versions]). Memory gathered for a provider send
    /// under one generation is dropped from that send when the generation moved
    /// ([Self::policy_generation_for]).
    policy_generation: std::sync::atomic::AtomicU64,
    /// P0-01.8: per thread, moved when that thread's recorded ceiling changes to another value
    /// (a first ceiling is not a change: callers compare the ceiling itself too).
    ceiling_versions: Mutex<HashMap<ThreadId, u64>>,
    /// P0-01.8: the durable revocation record of frozen session memory
    /// (`<data_dir>/memory_policy_stamps.json`): a random stamp replaced on every memory turn-off,
    /// and one per thread replaced when that thread's ceiling changes. A frozen session block
    /// records the stamps it was built under and is reused for a resumed session only while they
    /// are current ([Self::frozen_policy_stamps]). Fails closed: a missing or unreadable record
    /// reads as fresh random stamps, and a change removes the old record before it moves on. The
    /// lock also serializes the record's writes.
    policy_stamps: Mutex<PolicyStamps>,
    /// P0-01.8 (v1 #3973): a provider write that carries memory holds this shared while it
    /// writes ([Self::send_fence_read]); a memory-off change holds it exclusively around storing
    /// the change and moving the generation ([Self::send_fence_pause]), so no write gathered
    /// under the old policy starts after the change.
    send_fence: Arc<tokio::sync::RwLock<()>>,
    sync_enabled: AtomicBool,
    dream_enabled: AtomicBool,
    dream_require_l1_approval: AtomicBool,
    dream_model: Mutex<goat2_contracts::MemoryDreamModelConfig>,
    semantic_enabled: AtomicBool,
    episodic_retention: Mutex<MemoryEpisodicRetention>,
    ceilings: Mutex<HashMap<ThreadId, MemoryAccessCeiling>>,
    status_tx: watch::Sender<MemoryStatusSnapshot>,
    status_dirty: Arc<Notify>,
    vector_sync_dirty: Arc<Notify>,
    vector_sync_debounce_ms: std::sync::atomic::AtomicU64,
    sync_triggers: broadcast::Sender<SyncTrigger>,
    background_started: AtomicBool,
    download_in_flight: Arc<AtomicBool>,
    prewarm_in_flight: Arc<AtomicBool>,
    rebuild_cancel: Arc<AtomicBool>,
    auto_download_on_startup: AtomicBool,
    /// Host-known names for project/thread/bot memory files ([Self::set_label_resolver]).
    label_resolver: std::sync::RwLock<Option<Arc<dyn super::labels::MemoryLabelResolver>>>,
    #[cfg(test)]
    after_blocking_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Weak handle to this service, for background work started from `&self` methods.
    self_weak: std::sync::Weak<MemoryService>,
    /// A Pressure Dream check is wanted ([Self::maybe_trigger_pressure_dream]).
    pressure_pending: AtomicBool,
    /// A Pressure Dream worker task owns the pending flag.
    pressure_worker: AtomicBool,
}

struct AtomicFlagResetGuard(Arc<AtomicBool>);

impl Drop for AtomicFlagResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VectorRebuildOutcome {
    /// Rebuilt in memory and atomically persisted + installed at matching `mutation_epoch`.
    Committed { chunks: u32, cleared_stale: u32 },
    /// Existing vector index is already compatible and no files are stale.
    UpToDate { chunks: u32 },
    /// A store mutation (forget/write/remove/revert/sync) occurred during embedding; the stale
    /// in-memory build was discarded without writing to disk or modifying `vector_index`.
    Superseded,
    /// Embedder is not ready or rebuild was cancelled.
    Skipped,
}

/// Rebuilds `.index/bekko-vectors.{bin,meta.json}` without holding `store` across ONNX embedding
/// and without holding the embedder mutex across micro-batches:
/// 1. Snapshots `(root, mutation_epoch, stale_files, chunks)` briefly under `store`.
/// 2. Embeds in-memory in 16-chunk micro-batches, acquiring the embedder mutex only per batch and
///    checking `cancel` between batches (writes nothing to disk).
/// 3. Under `store`, verifies `mutation_epoch` is unchanged before committing to disk and swapping
///    in memory — guaranteeing a concurrent Permanent Forget or edit can never be undone!
fn rebuild_vectors_unlocked(
    store: &Arc<Mutex<MemoryStore>>,
    mm: &Arc<BekkoModelManager>,
    cancel: &AtomicBool,
    only_if_needed: bool,
) -> Result<VectorRebuildOutcome, MemoryError> {
    let _build_guard = mm
        .vector_build_lock
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if cancel.load(Ordering::Relaxed) || !mm.is_vector_ready() {
        return Ok(VectorRebuildOutcome::Skipped);
    }
    let (root, snapshot_epoch, snapshot_stale, chunks, reason) = {
        let s = store.lock().unwrap_or_else(|p| p.into_inner());
        let current_count = s.vector_index().chunk_count();
        let snapshot_stale = mm.status().stale_files;
        let needs = if only_if_needed {
            let idx = s.vector_index();
            snapshot_stale > 0
                || !idx.is_available()
                || mm.with_ready_embedder(|emb| emb.is_some_and(|e| !idx.is_compatible_with(e)))
        } else {
            true
        };
        if !needs {
            return Ok(VectorRebuildOutcome::UpToDate {
                chunks: current_count,
            });
        }
        let chunks = s.collect_vector_chunks()?;
        let idx = s.vector_index();
        let reason = if idx.version_mismatch() {
            "version_bump"
        } else if !idx.is_available() {
            "missing_or_invalid_index"
        } else if snapshot_stale > 0 {
            "changed_files"
        } else if mm.with_ready_embedder(|emb| emb.is_some_and(|e| !idx.is_compatible_with(e))) {
            "provider_changed"
        } else {
            "requested"
        };
        (
            s.root().to_path_buf(),
            s.mutation_epoch(),
            snapshot_stale,
            chunks,
            reason,
        )
    };

    let Some((model_id, model_sha256, dimension, provider)) = mm.with_ready_embedder(|emb| {
        emb.map(|e| {
            (
                e.model_id().to_owned(),
                e.model_sha256().to_owned(),
                e.dimension(),
                e.execution_provider().unwrap_or("unknown").to_owned(),
            )
        })
    }) else {
        return Ok(VectorRebuildOutcome::Skipped);
    };

    let items = chunks
        .iter()
        .map(|chunk| &chunk.path)
        .collect::<BTreeSet<_>>()
        .len();
    let started = Instant::now();
    let mut build_status = goat2_contracts::MemoryVectorBuildStatus {
        reason: reason.to_owned(),
        provider: provider.clone(),
        items: items.min(u32::MAX as usize) as u32,
        chunks: chunks.len().min(u32::MAX as usize) as u32,
        outcome: "building".to_owned(),
        duration_ms: None,
        error: None,
    };
    mm.update_vector_build(build_status.clone());
    tracing::info!(reason, items, "semantic vector index build started");
    let result: Result<VectorRebuildOutcome, MemoryError> = (|| {
        let built = goat2_memory::semantic::VectorIndex::build_in_memory_batched(
            &root,
            &model_id,
            &model_sha256,
            dimension,
            &chunks,
            Some(cancel),
            |texts| {
                mm.with_ready_embedder(|emb| match emb {
                    Some(e) => e.embed(texts),
                    None => Err(MemoryError::IndexUnavailable(
                        "embedder unloaded during vector rebuild".to_owned(),
                    )),
                })
            },
        )?;

        if cancel.load(Ordering::Relaxed) {
            return Ok(VectorRebuildOutcome::Skipped);
        }

        let mut s = store.lock().unwrap_or_else(|p| p.into_inner());
        match s.commit_rebuilt_vector_index(snapshot_epoch, built)? {
            Some(chunks) => Ok(VectorRebuildOutcome::Committed {
                chunks,
                cleared_stale: snapshot_stale,
            }),
            None => Ok(VectorRebuildOutcome::Superseded),
        }
    })();
    let duration_ms = started.elapsed().as_millis() as u64;
    // ONNX Runtime freed each run's tensors to glibc, which keeps them (PERF-P0-01).
    goat2_host_kit::heap::release_free_heap();
    build_status.duration_ms = Some(duration_ms.min(u32::MAX as u64) as u32);
    build_status.outcome = match &result {
        Ok(VectorRebuildOutcome::Committed { .. }) => "committed",
        Ok(VectorRebuildOutcome::Superseded) => "superseded",
        Ok(VectorRebuildOutcome::Skipped) => "cancelled",
        Ok(VectorRebuildOutcome::UpToDate { .. }) => "up_to_date",
        Err(_) => "failed",
    }
    .to_owned();
    if let Err(err) = &result {
        build_status.error = Some(err.to_string());
    }
    mm.update_vector_build(build_status);
    match &result {
        Ok(VectorRebuildOutcome::Committed { chunks, .. }) => {
            tracing::info!(provider = %provider, items, chunks, duration_ms, outcome = "committed", "semantic vector index build finished")
        }
        Ok(other) => {
            tracing::info!(provider = %provider, items, chunks = chunks.len(), duration_ms, outcome = ?other, "semantic vector index build finished")
        }
        Err(err) => {
            tracing::info!(provider = %provider, items, chunks = chunks.len(), duration_ms, error = %err, "semantic vector index build failed")
        }
    }
    result
}

impl MemoryService {
    /// Opens `<data_dir>/memory/` for `device_id` with initial `memory_enabled` and
    /// `memory_sync_enabled` flags.
    pub fn open(
        data_dir: PathBuf,
        device_id: impl Into<String>,
        memory_enabled: bool,
        memory_sync_enabled: bool,
    ) -> Result<Arc<Self>, MemoryError> {
        // The out-of-process embedding helper when goat2-host registered one, else in-process ONNX.
        let model_manager = super::embed_helper::host_model_manager(data_dir.clone());
        Self::open_internal(
            data_dir,
            device_id,
            memory_enabled,
            memory_sync_enabled,
            model_manager,
        )
    }

    /// Test constructor allowing injection of a custom [`BekkoModelManager`] (e.g. backed by a
    /// mock byte source and fake inference backend) without touching the network.
    #[cfg(test)]
    pub fn open_with_model_manager(
        data_dir: PathBuf,
        device_id: impl Into<String>,
        memory_enabled: bool,
        memory_sync_enabled: bool,
        model_manager: Arc<BekkoModelManager>,
    ) -> Result<Arc<Self>, MemoryError> {
        Self::open_internal(
            data_dir,
            device_id,
            memory_enabled,
            memory_sync_enabled,
            model_manager,
        )
    }

    fn open_internal(
        data_dir: PathBuf,
        device_id: impl Into<String>,
        memory_enabled: bool,
        memory_sync_enabled: bool,
        model_manager: Arc<BekkoModelManager>,
    ) -> Result<Arc<Self>, MemoryError> {
        let root = data_dir.join("memory");
        let store = MemoryStore::open(&root, device_id)?;
        let search_time_budget_ms = store.config().search_time_budget_ms;
        let sanitized_device = store.device_id().to_owned();
        let bot_notes =
            UnifiedBotNotesStore::open(data_dir.clone()).map_err(map_bot_notes_init_error)?;
        let dream = Arc::new(MemoryDreamEngine::new(root.clone(), DreamConfig::default()));
        dream.set_leader_oracle(Arc::new(super::dream::LocalStandaloneLeaderOracle::new(
            sanitized_device.clone(),
        )));

        let initial_vec_chunks = store.vector_index().chunk_count();
        let initial_stale = model_manager.status().stale_files;
        model_manager.update_index_counts(initial_vec_chunks, initial_stale);

        let semantic_enabled = model_manager.is_enabled();
        let dream_enabled = true;
        let dream_require_l1_approval = true;
        let episodic_retention = MemoryEpisodicRetention::Days90;

        let mut initial_status = store.status_snapshot(memory_enabled, memory_sync_enabled)?;
        initial_status.semantic = model_manager.status();
        initial_status.episodic_retention = episodic_retention;
        initial_status.dream_enabled = dream_enabled;
        initial_status.dream_require_l1_approval = dream_require_l1_approval;
        initial_status.dream_stage = dream.current_stage().map(|s| s.as_str().to_owned());

        let initial_cursor = dream.cursor_store().load().unwrap_or_default();
        if let Err(err) = dream.expire_stale_pending_l1_approvals_sync() {
            tracing::warn!(%err, "failed to expire stale pending L1 approvals on startup");
        }
        let initial_pending_l1_list = dream.pending_l1_approvals().ok().unwrap_or_default();
        let initial_pending_l1 = initial_pending_l1_list.first().cloned();
        let initial_dream_model = goat2_contracts::MemoryDreamModelConfig::default();
        initial_status.memory_root_path = root.display().to_string();
        initial_status.dream_leader_device = Some(sanitized_device.clone());
        initial_status.dream_pending_sessions = initial_cursor.completed_sessions_since_dream;
        initial_status.dream_last_run_at = initial_cursor.last_dream_at;
        initial_status.has_git_dir = root.join(".git").exists();
        initial_status.pending_l1_approval = initial_pending_l1;
        initial_status.pending_l1_approvals = initial_pending_l1_list;
        initial_status.dream_model = Some(initial_dream_model.clone());
        initial_status.tombstone_purge_progress =
            compute_tombstone_purge_progress(&root, &sanitized_device);
        let (status_tx, _) = watch::channel(initial_status);
        let (sync_triggers, _) = broadcast::channel(64);
        let receipts = Arc::new(TurnMemoryReceiptStore::with_memory_root(root.clone()));
        let policy_stamps = read_policy_stamps(&data_dir);
        Ok(Arc::new_cyclic(|self_weak| Self {
            data_dir,
            memory_root: root,
            device_id: sanitized_device,
            store: Arc::new(Mutex::new(store)),
            receipts,
            bot_notes: Arc::new(bot_notes),
            dream,
            model_manager,
            search_time_budget_ms,
            extractor: Mutex::new(None),
            episodic_llm: Arc::new(std::sync::RwLock::new(None)),
            watcher: Mutex::new(None),
            dream_scheduler: Mutex::new(None),
            peer_access: Mutex::new(None),
            tombstone_ack_lock: Mutex::new(()),
            external: Arc::new(ExternalState::default()),
            enabled: AtomicBool::new(memory_enabled),
            policy_generation: std::sync::atomic::AtomicU64::new(0),
            ceiling_versions: Mutex::new(HashMap::new()),
            policy_stamps: Mutex::new(policy_stamps),
            send_fence: Arc::new(tokio::sync::RwLock::new(())),
            sync_enabled: AtomicBool::new(memory_sync_enabled),
            dream_enabled: AtomicBool::new(dream_enabled),
            dream_require_l1_approval: AtomicBool::new(dream_require_l1_approval),
            dream_model: Mutex::new(initial_dream_model),
            semantic_enabled: AtomicBool::new(semantic_enabled),
            episodic_retention: Mutex::new(episodic_retention),
            ceilings: Mutex::new(HashMap::new()),
            status_tx,
            status_dirty: Arc::new(Notify::new()),
            vector_sync_dirty: Arc::new(Notify::new()),
            vector_sync_debounce_ms: std::sync::atomic::AtomicU64::new(2_000),
            sync_triggers,
            background_started: AtomicBool::new(false),
            download_in_flight: Arc::new(AtomicBool::new(false)),
            prewarm_in_flight: Arc::new(AtomicBool::new(false)),
            rebuild_cancel: Arc::new(AtomicBool::new(false)),
            auto_download_on_startup: AtomicBool::new(false),
            label_resolver: std::sync::RwLock::new(None),
            #[cfg(test)]
            after_blocking_hook: Mutex::new(None),
            self_weak: self_weak.clone(),
            pressure_pending: AtomicBool::new(false),
            pressure_worker: AtomicBool::new(false),
        }))
    }

    /// Installs or clears the Stage 1 structured LLM episodic extractor. Updates the shared slot
    /// directly so an already-spawned [`EpisodicExtractor`] worker immediately picks it up.
    pub fn set_episodic_llm_extractor(&self, extractor: Option<Arc<dyn EpisodicLlmExtractor>>) {
        *self.episodic_llm.write().unwrap_or_else(|p| p.into_inner()) = extractor;
    }

    /// Overrides whether [`Self::start_background`] triggers an automatic non-blocking Bekko model
    /// download when semantic search is enabled and artifacts are missing on disk.
    pub fn set_auto_download_on_startup(&self, enabled: bool) {
        self.auto_download_on_startup
            .store(enabled, Ordering::SeqCst);
    }

    /// Returns a strong `Arc<MemoryService>` handle from this service's weak self-pointer.
    pub fn upgrade_arc(&self) -> Option<Arc<Self>> {
        self.self_weak.upgrade()
    }

    #[cfg(test)]
    pub(crate) fn set_vector_sync_debounce_ms_for_test(&self, ms: u64) {
        self.vector_sync_debounce_ms.store(ms, Ordering::SeqCst);
    }

    /// Signals the debounced background semantic vector sync loop after a local/synced write marks
    /// files stale, so `semantic.staleFiles` clears automatically without manual rebuilds.
    pub(super) fn schedule_vector_sync(&self) {
        if self.is_enabled()
            && self.is_semantic_enabled()
            && self.model_manager.is_installed_on_disk()
            && !self.rebuild_cancel.load(Ordering::Relaxed)
        {
            self.vector_sync_dirty.notify_one();
        }
    }

    /// Installs the host's lookup of project names, thread titles and bot names, overlaid on
    /// [Self::list_files] results as display labels.
    pub fn set_label_resolver(&self, resolver: Arc<dyn super::labels::MemoryLabelResolver>) {
        *self
            .label_resolver
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(resolver);
    }

    /// Records that an engine session started, keeping the Bekko embedder warm while active and
    /// triggering a non-blocking single-flight background prewarm if artifacts are already on disk
    /// (recovering automatically after an idle auto-unload).
    pub fn on_session_started(&self) {
        self.model_manager.on_session_started();
        self.maybe_schedule_background_prewarm();
    }

    /// Records that an engine session ended (the idle auto-unload counts from the last embedding call).
    pub fn on_session_ended(&self) {
        self.model_manager.on_session_ended();
    }

    /// Triggers a non-blocking single-flight background prewarm of the local semantic embedder
    /// at turn start if memory + semantic search are enabled and artifacts are already on disk.
    pub fn trigger_turn_prewarm(&self) {
        self.maybe_schedule_background_prewarm();
    }

    fn maybe_schedule_background_prewarm(&self) {
        if self.is_enabled()
            && self.is_semantic_enabled()
            && !self.model_manager.is_vector_ready()
            && self.model_manager.status().state
                == goat2_contracts::MemorySemanticState::ReadyUnloaded
            && self.model_manager.is_installed_on_disk()
            && !self.rebuild_cancel.load(Ordering::Relaxed)
        {
            self.spawn_prewarm_and_sync_vectors();
        }
    }

    /// Attaches or clears the live Pen [`crate::ws::peer::PeerAccess`] table for fail-closed
    /// outbound `/mesh/memory` trust enforcement.
    pub fn set_peer_access(&self, access: Option<Arc<crate::ws::peer::PeerAccess>>) {
        *self.peer_access.lock().unwrap_or_else(|p| p.into_inner()) = access;
    }

    /// Returns the live Pen [`crate::ws::peer::PeerAccess`] table, if attached.
    pub fn peer_access(&self) -> Option<Arc<crate::ws::peer::PeerAccess>> {
        self.peer_access
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Host data directory (`<data_dir>`).
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Root directory of the markdown memory store (`<data_dir>/memory`).
    pub fn memory_root(&self) -> &Path {
        &self.memory_root
    }

    /// Shared Bekko `a8m` local semantic model manager.
    pub fn model_manager(&self) -> &Arc<BekkoModelManager> {
        &self.model_manager
    }

    /// Current `memory_dream_enabled` host setting.
    pub fn is_dream_enabled(&self) -> bool {
        self.dream_enabled.load(Ordering::Relaxed)
    }

    /// Current `memory_dream_require_l1_approval` host setting.
    pub fn dream_require_l1_approval(&self) -> bool {
        self.dream_require_l1_approval.load(Ordering::Relaxed)
    }

    /// Current `memory_semantic_enabled` host setting.
    pub fn is_semantic_enabled(&self) -> bool {
        self.semantic_enabled.load(Ordering::Relaxed)
    }

    /// Current `memory_episodic_retention` host setting.
    pub fn episodic_retention(&self) -> MemoryEpisodicRetention {
        *self
            .episodic_retention
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Persists the person-configured list of provider instances authorized for Tier 1 / Tier 2
    /// dreaming semantic consolidation into `<memory_root>/.dream/model_policy.json`.
    pub fn sync_dream_authorized_providers(&self, providers: &[String]) {
        if let Err(err) = self.dream.sync_egress(providers) {
            tracing::warn!(%err, "failed to persist dream authorized providers");
        }
        self.mark_status_dirty();
    }
}

fn map_bot_notes_init_error(err: BotNotesError) -> MemoryError {
    match err {
        BotNotesError::Memory(m) => m,
        BotNotesError::SymlinkRefused { path } => MemoryError::SymlinkRefused { path },
        BotNotesError::Io(e) => MemoryError::Io(e),
        BotNotesError::Sqlite(e) => MemoryError::Sqlite(e),
        other => MemoryError::InvalidRequest(other.to_string()),
    }
}

#[cfg(test)]
mod tests;
