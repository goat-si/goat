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
use super::extract::{EpisodicExtractor, ExtractionOutcome, TurnDigest};
use super::model_manager::BekkoModelManager;
use super::receipts::TurnMemoryReceiptStore;
use super::search_embed::{PrecomputedQueryEmbedder, precompute_query_vectors};
use super::watcher::{
    ExternalMemoryChange, MemoryWatcherConfig, MemoryWatcherHandle, spawn_memory_watcher,
};

/// Periodic GC interval for sync journal cleanup and incremental SQLite vacuum.
const PERIODIC_GC_INTERVAL: Duration = Duration::from_secs(60);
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
    SyncNow { device_id: Option<String> },
    /// A local synced write/forget occurred; notify connected peer sessions immediately.
    LocalWrite,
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

/// One member write of [MemoryService::write_family_v2]: applied only while the file still hashes
/// to `base_sha256` (an empty file hashes like `""`); a file already at `new_sha256` is skipped.
#[derive(Debug, Clone)]
pub struct FamilyWrite {
    pub req: EditRequest,
    pub base_sha256: String,
    pub new_sha256: String,
}

/// Outcome of one member of [MemoryService::write_family_v2].
#[derive(Debug, Clone)]
pub enum FamilyWriteOutcome {
    Written(MemoryEditResult),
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
/// checked before the first write; then, right before each further write, every member this call
/// already wrote (or found written) is re-read from disk and must still hold exactly its new
/// content. An external editor that changed a receiver after it was written therefore stops the
/// family before the member losing lines to that receiver is written. `after_write` runs after
/// each successful write (watcher bookkeeping; tests use it to mutate the disk in between).
pub(crate) fn apply_family_writes(
    s: &mut MemoryStore,
    writes: Vec<FamilyWrite>,
    opts: &WriteV2Options,
    mut after_write: impl FnMut(&str),
) -> Result<Vec<Result<FamilyWriteOutcome, MemoryError>>, MemoryError> {
    let conflict = |path: &str| MemoryError::Conflict {
        current_revision: path.to_owned(),
        current_content: String::new(),
    };
    let mut already = Vec::with_capacity(writes.len());
    for w in &writes {
        let sha = current_sha(s, &w.req.path)?;
        if sha == w.new_sha256 {
            already.push(true);
        } else if sha == w.base_sha256 {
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
            results.push(Ok(FamilyWriteOutcome::AlreadyWritten));
            settled.push((path, w.new_sha256));
            continue;
        }
        if current_sha(s, &path)? != w.base_sha256 {
            results.push(Err(conflict(&path)));
            return Ok(results);
        }
        match s.write_file_v2(w.req, opts.clone()) {
            Ok((res, _)) => {
                after_write(&path);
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
    watcher: Mutex<Option<Arc<MemoryWatcherHandle>>>,
    dream_scheduler: Mutex<Option<DreamSchedulerHandle>>,
    peer_access: Mutex<Option<Arc<crate::ws::peer::PeerAccess>>>,
    tombstone_ack_lock: Mutex<()>,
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
    semantic_enabled: AtomicBool,
    episodic_retention: Mutex<MemoryEpisodicRetention>,
    ceilings: Mutex<HashMap<ThreadId, MemoryAccessCeiling>>,
    status_tx: watch::Sender<MemoryStatusSnapshot>,
    status_dirty: Arc<Notify>,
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
        let initial_pending_l1 = dream.pending_l1_approval().ok().flatten();
        initial_status.memory_root_path = root.display().to_string();
        initial_status.dream_leader_device = Some(sanitized_device.clone());
        initial_status.dream_pending_sessions = initial_cursor.completed_sessions_since_dream;
        initial_status.dream_last_run_at = initial_cursor.last_dream_at;
        initial_status.has_git_dir = root.join(".git").exists();
        initial_status.pending_l1_approval = initial_pending_l1;
        initial_status.tombstone_purge_progress =
            compute_tombstone_purge_progress(&root, &sanitized_device);
        let (status_tx, _) = watch::channel(initial_status);
        let (sync_triggers, _) = broadcast::channel(64);
        let receipts = Arc::new(TurnMemoryReceiptStore::with_memory_root(root.clone()));
        let policy_stamps = read_policy_stamps(&data_dir);
        Ok(Arc::new(Self {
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
            watcher: Mutex::new(None),
            dream_scheduler: Mutex::new(None),
            peer_access: Mutex::new(None),
            tombstone_ack_lock: Mutex::new(()),
            enabled: AtomicBool::new(memory_enabled),
            policy_generation: std::sync::atomic::AtomicU64::new(0),
            ceiling_versions: Mutex::new(HashMap::new()),
            policy_stamps: Mutex::new(policy_stamps),
            send_fence: Arc::new(tokio::sync::RwLock::new(())),
            sync_enabled: AtomicBool::new(memory_sync_enabled),
            dream_enabled: AtomicBool::new(dream_enabled),
            dream_require_l1_approval: AtomicBool::new(dream_require_l1_approval),
            semantic_enabled: AtomicBool::new(semantic_enabled),
            episodic_retention: Mutex::new(episodic_retention),
            ceilings: Mutex::new(HashMap::new()),
            status_tx,
            status_dirty: Arc::new(Notify::new()),
            sync_triggers,
            background_started: AtomicBool::new(false),
            download_in_flight: Arc::new(AtomicBool::new(false)),
            prewarm_in_flight: Arc::new(AtomicBool::new(false)),
            rebuild_cancel: Arc::new(AtomicBool::new(false)),
            auto_download_on_startup: AtomicBool::new(false),
            label_resolver: std::sync::RwLock::new(None),
            #[cfg(test)]
            after_blocking_hook: Mutex::new(None),
        }))
    }

    /// Overrides whether [`Self::start_background`] triggers an automatic non-blocking Bekko model
    /// download when semantic search is enabled and artifacts are missing on disk.
    pub fn set_auto_download_on_startup(&self, enabled: bool) {
        self.auto_download_on_startup
            .store(enabled, Ordering::SeqCst);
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

    /// Current live stage of an active transactional dream run, if any.
    pub fn current_dream_stage(&self) -> Option<DreamStage> {
        self.dream.current_stage()
    }

    /// Cancels an in-flight dreaming run if one is currently executing.
    pub fn cancel_dream(&self) -> bool {
        self.dream.cancel_current_dream()
    }

    /// Loads any staged `MEMORY.md` dreaming proposal awaiting explicit user approval.
    pub fn pending_l1_approval(&self) -> Result<Option<MemoryPendingL1Approval>, MemoryError> {
        self.dream.pending_l1_approval()
    }

    /// Approves and commits a staged `MEMORY.md` dreaming proposal, then refreshes status.
    pub async fn approve_pending_l1_approval(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<MemoryPendingL1ActionResult, MemoryError> {
        let applied = self
            .dream
            .approve_pending_l1_matching(self, expected_run_id.as_deref())
            .await?;
        let _ = self.refresh_status_now().await;
        match applied {
            Some((run_id, revision)) => Ok(MemoryPendingL1ActionResult {
                approved: true,
                applied: true,
                run_id: Some(run_id),
                revision: Some(revision),
            }),
            None => Ok(MemoryPendingL1ActionResult {
                approved: true,
                applied: false,
                run_id: expected_run_id,
                revision: None,
            }),
        }
    }

    /// Rejects and discards a staged `MEMORY.md` dreaming proposal without modifying `MEMORY.md`,
    /// then refreshes status.
    pub async fn reject_pending_l1_approval(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<MemoryPendingL1ActionResult, MemoryError> {
        let dream = Arc::clone(&self.dream);
        let exp = expected_run_id.clone();
        let dismissed =
            tokio::task::spawn_blocking(move || dream.dismiss_pending_l1_matching(exp.as_deref()))
                .await
                .map_err(|e| {
                    MemoryError::Io(std::io::Error::other(format!(
                        "pending L1 dismiss worker failed: {e}"
                    )))
                })??;
        let _ = self.refresh_status_now().await;
        match dismissed {
            Some(run_id) => Ok(MemoryPendingL1ActionResult {
                approved: false,
                applied: true,
                run_id: Some(run_id),
                revision: None,
            }),
            None => Ok(MemoryPendingL1ActionResult {
                approved: false,
                applied: false,
                run_id: expected_run_id,
                revision: None,
            }),
        }
    }

    /// Recovers any orphaned `.dream/<runId>/` staging folders on boot.
    pub async fn recover_incomplete_dreams(&self) -> Result<DreamRecoverySummary, MemoryError> {
        self.dream.recover_incomplete_dreams(self).await
    }

    /// Runs the 4-stage Home-leader transactional dreaming pipeline and logs a single `Dreaming`
    /// run in `.history/runs.jsonl` when files are modified.
    pub async fn run_transactional_dream_now(
        &self,
        opts: TransactionalDreamOptions,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let now = Utc::now();
        let outcome = self.dream.run_transactional_dream(self, now, &opts).await?;
        if !opts.dry_run && !outcome.cancelled && !outcome.file_changes.is_empty() {
            let total_added: u32 = outcome.file_changes.iter().map(|f| f.facts_added).sum();
            let total_moved: u32 = outcome
                .file_changes
                .iter()
                .map(|f| f.facts_moved_to_history)
                .sum();
            let summary = format!(
                "+{total_added} facts added, {total_moved} moved to History, 0 removed · {} files",
                outcome.file_changes.len()
            );
            let files: Vec<MemoryHistoryRunFileDiff> = outcome
                .file_changes
                .iter()
                .filter(|f| f.after_revision.is_some())
                .map(|f| MemoryHistoryRunFileDiff {
                    page_id: resolve_page_id(&f.path, &f.after_content, Some(&f.before_content)),
                    path: f.path.clone(),
                    before_revision: f.before_revision.clone(),
                    after_revision: f.after_revision.clone(),
                    unified_diff: f.unified_diff.clone(),
                    facts_added: f.facts_added,
                    facts_moved_to_history: f.facts_moved_to_history,
                    facts_removed: f.facts_removed,
                })
                .collect();
            if !files.is_empty() {
                let run = MemoryHistoryRun {
                    run_id: outcome.report.run_id.clone(),
                    kind: MemoryHistoryRunKind::Dreaming,
                    at: outcome.report.finished_at.clone(),
                    actor: "memory-dream".to_owned(),
                    device_id: self.device_id.clone(),
                    summary,
                    revertible: true,
                    reverted_by: None,
                    files,
                };
                if let Err(err) = self.run_blocking(move |s| s.append_history_run(run)).await {
                    tracing::warn!(%err, "failed to record dreaming run in .history/runs.jsonl");
                }
            }
        }
        if !opts.dry_run && !outcome.cancelled {
            self.mark_status_dirty();
        }
        Ok(outcome)
    }

    /// Starts the async post-session episodic extraction queue (idempotent).
    pub fn ensure_extractor_started(self: &Arc<Self>) {
        let mut guard = self.extractor.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let cb = Arc::new(move |outcome: &ExtractionOutcome, digest: &TurnDigest| {
            let Some(svc) = weak.upgrade() else {
                return;
            };
            if outcome.appended
                && let Some(ref shard_path) = outcome.shard_path
            {
                if let Ok(abs) = resolve_no_symlinks(svc.memory_root(), Path::new(shard_path))
                    && let Ok(content) = fs::read_to_string(&abs)
                    && let Some(w) = svc.watcher_handle()
                {
                    w.notify_internal_write(shard_path, &content);
                }
                let shard = shard_path.clone();
                let appended = outcome.appended_markdown.clone().unwrap_or_default();
                let added: u32 = outcome
                    .entries
                    .iter()
                    .map(|e| u32::try_from(e.bullets.len()).unwrap_or(u32::MAX))
                    .sum();
                let at = digest
                    .observed_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true);
                let date = digest.observed_at.format("%Y-%m-%d").to_string();
                let device_id = svc.device_id.clone();
                let page_id = sanitize_slug(&shard);
                let unified_diff: String = appended
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(|l| format!("+{l}\n"))
                    .collect();
                let res = svc.with_store(move |s| {
                    s.record_local_episodic_append(&shard, &appended)?;
                    s.append_history_run(MemoryHistoryRun {
                        run_id: format!("extract-{}", Uuid::new_v4().simple()),
                        kind: MemoryHistoryRunKind::Extraction,
                        at,
                        actor: "memory-extract".to_owned(),
                        device_id,
                        summary: format!("+{added} notes appended to episodic/{date}"),
                        revertible: false,
                        reverted_by: None,
                        files: vec![MemoryHistoryRunFileDiff {
                            page_id,
                            path: shard,
                            before_revision: None,
                            after_revision: None,
                            unified_diff,
                            facts_added: added,
                            facts_moved_to_history: 0,
                            facts_removed: 0,
                        }],
                    })
                });
                if let Err(err) = res {
                    tracing::warn!(%err, "failed to index/record extracted episodic entries");
                }
                svc.mark_status_dirty();
                let _ = svc.sync_triggers.send(SyncTrigger::LocalWrite);
            }
        });
        let extractor = EpisodicExtractor::spawn(
            self.memory_root.clone(),
            self.device_id.clone(),
            self.is_enabled(),
            Some(cb),
        );
        *guard = Some(extractor);
    }

    /// Non-blocking post-session hook called on `RunOutcome::Completed`.
    /// Increments the non-incognito completed session counter for automatic dreaming and enqueues
    /// the structured turn digest into the async episodic extractor.
    pub fn on_session_run_completed(self: &Arc<Self>, digest: TurnDigest) -> bool {
        if !digest.is_incognito {
            let _ = self.dream.cursor_store().record_completed_session();
            self.mark_status_dirty();
        }
        self.ensure_extractor_started();
        let guard = self.extractor.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().is_some_and(|ex| ex.enqueue(digest))
    }

    /// Starts the 750ms-debounced recursive filesystem watcher on `<dataDir>/memory/` (idempotent).
    pub fn start_watcher(
        self: &Arc<Self>,
        config: MemoryWatcherConfig,
    ) -> Result<(), std::io::Error> {
        let mut guard = self.watcher.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return Ok(());
        }
        let weak = Arc::downgrade(self);
        let handle = spawn_memory_watcher(
            self.memory_root.clone(),
            config,
            Arc::new(move |changes| {
                let Some(svc) = weak.upgrade() else {
                    return;
                };
                svc.handle_external_fs_changes(changes);
            }),
        )?;
        *guard = Some(Arc::new(handle));
        Ok(())
    }

    fn handle_external_fs_changes(self: &Arc<Self>, changes: Vec<ExternalMemoryChange>) {
        if changes.is_empty() {
            return;
        }
        let mut stale_count: u32 = 0;
        let mut recorded: Vec<(String, Option<String>, bool)> = Vec::new();
        for change in changes {
            stale_count = stale_count.saturating_add(1);
            match change {
                ExternalMemoryChange::Modified {
                    path,
                    content,
                    record_history_snapshot,
                    ..
                } => {
                    recorded.push((path, Some(content), record_history_snapshot));
                }
                ExternalMemoryChange::Removed { path } => recorded.push((path, None, true)),
            }
        }
        if !recorded.is_empty() {
            let _ = self.with_store(move |s| {
                for (path, content, record_history) in &recorded {
                    if let Err(err) = s.record_external_change_with_history(
                        path,
                        content.as_deref(),
                        "external-editor",
                        *record_history,
                    ) {
                        tracing::debug!(%path, %err, "skipped external memory change");
                    }
                }
                Ok(())
            });
        }

        let current_sem = self.model_manager.status();
        self.model_manager.update_index_counts(
            current_sem.indexed_chunks,
            current_sem.stale_files.saturating_add(stale_count),
        );

        let svc_clone = Arc::clone(self);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = svc_clone.rebuild_index().await;
                let _ = svc_clone.sync_triggers.send(SyncTrigger::LocalWrite);
            });
        }
        self.mark_status_dirty();
    }

    /// Starts the hourly Home-leader transactional dreaming background scheduler (idempotent).
    pub fn start_transactional_dream_scheduler(
        self: &Arc<Self>,
        check_interval: Duration,
    ) -> DreamSchedulerHandle {
        let mut guard = self
            .dream_scheduler
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.as_ref() {
            return existing.clone();
        }
        let handle = spawn_transactional_dream_scheduler(
            Arc::clone(self),
            Arc::clone(&self.dream),
            check_interval,
        );
        *guard = Some(handle.clone());
        handle
    }

    /// Cleanly shuts down background memory workers (watcher, dream scheduler, extractor, model).
    pub fn shutdown(&self) {
        if let Some(w) = self
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            w.shutdown();
        }
        if let Some(s) = self
            .dream_scheduler
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            s.shutdown();
        }
        if let Some(ex) = self
            .extractor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(ex.shutdown());
            } else {
                drop(ex);
            }
        }
        self.rebuild_cancel.store(true, Ordering::SeqCst);
        self.model_manager.cancel_download();
        let _ = self.model_manager.unload();
    }

    /// Lists day-grouped history runs from `<memory_root>/.history/runs.jsonl` (newest first).
    pub async fn list_history_runs(
        &self,
        limit: Option<usize>,
        kind: Option<MemoryHistoryRunKind>,
    ) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
        self.run_blocking(move |s| s.list_history_runs(limit, kind))
            .await
    }

    /// Reverts a recorded history run (or one file within it) through the store's non-destructive
    /// 3-way reverse merge with tombstone re-checks (Invariants #4 and #10), recording a revertible
    /// `Revert` run.
    pub async fn revert_run(
        &self,
        run_id: String,
        target_path: Option<String>,
    ) -> Result<MemoryRevertResult, MemoryError> {
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = s.revert_run(&run_id, target_path.as_deref(), "ui-revert")?;
                if let Some(guard) = mutation.as_ref() {
                    for path in &res.restored_files {
                        guard.record_sync_from_disk(path);
                    }
                    if !res.merged_with_later_edits.is_empty()
                        && let Ok(conflicts) = s.list_files(Some("conflicts"), true)
                    {
                        let revert_suffix = format!("-0-revert-{}.md", sanitize_slug(&run_id));
                        for entry in conflicts {
                            if entry.path.ends_with(&revert_suffix) {
                                guard.record_sync_from_disk(&entry.path);
                            }
                        }
                    }
                }
                Ok(res)
            })
            .await?;
        if !res.restored_files.is_empty() {
            self.model_manager
                .mark_files_stale(u32::try_from(res.restored_files.len()).unwrap_or(u32::MAX));
        }
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    /// Removes a memory page revertibly through [`MemoryStore::remove_file`] (pinned pre-image plus a
    /// revertible `Remove` run). A `base_revision` that no longer matches refuses with `Conflict`.
    pub async fn remove_file(
        &self,
        path: String,
        base_revision: Option<String>,
        actor: &str,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        let actor = actor.to_owned();
        let watcher = self.watcher_handle();
        let run = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                if let Some(expected) = base_revision.as_deref() {
                    let current = s.read_file(&path, false)?;
                    if current.revision != expected {
                        return Err(MemoryError::Conflict {
                            current_revision: current.revision,
                            current_content: current.content,
                        });
                    }
                }
                let run = s.remove_file(&path, &actor)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_remove(&path);
                }
                Ok(run)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(run)
    }

    /// Executes a semantic model lifecycle action (`download | prewarm | unload | rebuild | cancel`).
    pub async fn handle_semantic_action(
        &self,
        action: &str,
    ) -> Result<MemorySemanticStatus, MemoryError> {
        match action.trim() {
            "download" => Ok(self.spawn_background_download(true)),
            "cancel" => {
                self.model_manager.cancel_download();
                self.mark_status_dirty();
                Ok(self.model_manager.status())
            }
            "prewarm" => {
                let mm = Arc::clone(&self.model_manager);
                let status = tokio::task::spawn_blocking(move || mm.prewarm())
                    .await
                    .map_err(|e| {
                        MemoryError::Io(std::io::Error::other(format!(
                            "memory semantic prewarm worker failed: {e}"
                        )))
                    })?;
                self.mark_status_dirty();
                Ok(status)
            }
            "unload" => {
                let status = self.model_manager.unload();
                self.mark_status_dirty();
                Ok(status)
            }
            "rebuild" => {
                self.rebuild_fts_and_vectors().await?;
                Ok(self.semantic_status())
            }
            other => Err(MemoryError::InvalidRequest(format!(
                "unsupported memory semantic action: {other}"
            ))),
        }
    }

    fn spawn_background_download(&self, force_on_metered: bool) -> MemorySemanticStatus {
        if !self.model_manager.is_enabled() {
            return self.model_manager.status();
        }
        if self.model_manager.is_installed_on_disk() {
            if !self.model_manager.is_vector_ready() {
                self.spawn_prewarm_and_sync_vectors();
            }
            return self.model_manager.status();
        }
        if self
            .download_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return self.model_manager.status();
        }

        let flag_guard = AtomicFlagResetGuard(Arc::clone(&self.download_in_flight));
        let cancel_rx = self.model_manager.prepare_cancel_receiver();
        if !self.model_manager.is_enabled() || self.rebuild_cancel.load(Ordering::Relaxed) {
            drop(flag_guard);
            return self.model_manager.status();
        }

        let status = if force_on_metered {
            self.model_manager.mark_download_starting()
        } else {
            self.model_manager.status()
        };
        self.mark_status_dirty();

        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let status_dirty = Arc::clone(&self.status_dirty);
        let rebuild_cancel = Arc::clone(&self.rebuild_cancel);
        tokio::spawn(async move {
            let _guard = flag_guard;
            let download_res = mm.download_with_cancel(cancel_rx, force_on_metered).await;
            if download_res.is_ok() && mm.is_enabled() && !rebuild_cancel.load(Ordering::Relaxed) {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
                if mm.is_vector_ready() && !rebuild_cancel.load(Ordering::Relaxed) {
                    let mm_for_vec = Arc::clone(&mm);
                    let store_for_vec = Arc::clone(&store);
                    let cancel_for_vec = Arc::clone(&rebuild_cancel);
                    let vec_res = tokio::task::spawn_blocking(move || {
                        rebuild_vectors_unlocked(
                            &store_for_vec,
                            &mm_for_vec,
                            &cancel_for_vec,
                            false,
                        )
                    })
                    .await;
                    match vec_res {
                        Ok(Ok(VectorRebuildOutcome::Committed {
                            chunks,
                            cleared_stale,
                        })) => {
                            mm.record_vector_rebuild_complete(chunks, cleared_stale);
                        }
                        Ok(Ok(VectorRebuildOutcome::UpToDate { chunks })) => {
                            let stale = mm.status().stale_files;
                            mm.update_index_counts(chunks, stale);
                        }
                        Ok(Ok(
                            VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped,
                        )) => {}
                        Ok(Err(err)) => {
                            mm.record_semantic_failure(&err);
                            tracing::warn!(%err, "semantic index build failed; using Exact+FTS5 fallback after Bekko download");
                        }
                        Err(err) => {
                            tracing::warn!(%err, "semantic vector index worker failed after Bekko download");
                        }
                    }
                }
            }
            status_dirty.notify_one();
        });
        status
    }

    fn spawn_prewarm_and_sync_vectors(&self) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .prewarm_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let flag_guard = AtomicFlagResetGuard(Arc::clone(&self.prewarm_in_flight));
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let status_dirty = Arc::clone(&self.status_dirty);
        let rebuild_cancel = Arc::clone(&self.rebuild_cancel);
        rt.spawn(async move {
            let _guard = flag_guard;
            if !mm.is_enabled() || rebuild_cancel.load(Ordering::Relaxed) {
                return;
            }
            if !mm.is_vector_ready() {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
            }
            if mm.is_vector_ready() && !rebuild_cancel.load(Ordering::Relaxed) {
                let mm_for_vec = Arc::clone(&mm);
                let store_for_vec = Arc::clone(&store);
                let cancel_for_vec = Arc::clone(&rebuild_cancel);
                let vec_res = tokio::task::spawn_blocking(move || {
                    rebuild_vectors_unlocked(&store_for_vec, &mm_for_vec, &cancel_for_vec, true)
                })
                .await;
                match vec_res {
                    Ok(Ok(VectorRebuildOutcome::Committed {
                        chunks,
                        cleared_stale,
                    })) => {
                        mm.record_vector_rebuild_complete(chunks, cleared_stale);
                    }
                    Ok(Ok(VectorRebuildOutcome::UpToDate { chunks })) => {
                        let stale = mm.status().stale_files;
                        mm.update_index_counts(chunks, stale);
                    }
                    Ok(Ok(VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped)) => {}
                    Ok(Err(err)) => {
                        mm.record_semantic_failure(&err);
                        tracing::warn!(%err, "semantic index sync failed; using Exact+FTS5 fallback after prewarm");
                    }
                    Err(err) => {
                        tracing::warn!(%err, "semantic vector index worker failed after prewarm");
                    }
                }
            }
            status_dirty.notify_one();
        });
    }

    async fn rebuild_fts_and_vectors(
        &self,
    ) -> Result<(MemoryRebuildIndexResult, u32), MemoryError> {
        if self.is_semantic_enabled()
            && !self.model_manager.is_vector_ready()
            && self.model_manager.is_installed_on_disk()
        {
            let mm_prewarm = Arc::clone(&self.model_manager);
            let _ = tokio::task::spawn_blocking(move || mm_prewarm.prewarm()).await;
        }
        let fts = self.run_blocking(|s| s.rebuild_index()).await?;
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let cancel = Arc::clone(&self.rebuild_cancel);
        let vec_outcome = tokio::task::spawn_blocking(move || {
            rebuild_vectors_unlocked(&store, &mm, &cancel, false)
        })
        .await
        .map_err(|e| {
            MemoryError::Io(std::io::Error::other(format!(
                "memory vector rebuild worker failed: {e}"
            )))
        })??;
        let vec_chunks = match vec_outcome {
            VectorRebuildOutcome::Committed {
                chunks,
                cleared_stale,
            } => {
                self.model_manager
                    .record_vector_rebuild_complete(chunks, cleared_stale);
                chunks
            }
            VectorRebuildOutcome::UpToDate { chunks } => {
                let stale = self.model_manager.status().stale_files;
                self.model_manager.update_index_counts(chunks, stale);
                chunks
            }
            VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped => {
                let existing = self
                    .run_blocking(|s| Ok(s.vector_index().chunk_count()))
                    .await?;
                let stale = self.model_manager.status().stale_files;
                self.model_manager.update_index_counts(existing, stale);
                existing
            }
        };
        self.mark_status_dirty();
        Ok((fts, vec_chunks))
    }

    /// Returns the current wire [`MemorySemanticStatus`].
    pub fn semantic_status(&self) -> MemorySemanticStatus {
        let mut status = self.model_manager.status();
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        status.last_built_at = store
            .vector_index()
            .meta()
            .and_then(|m| m.last_built_at.clone());
        status
    }

    /// Renders the exact frozen L1 block a session for `bot_id` would receive (the same
    /// `MemoryStore::build_l1_context_v2_with` call sessions use), with per-slot budget accounting.
    pub async fn effective_prompt_preview(
        &self,
        bot_id: Option<String>,
        exclude_shared_memory: bool,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        let opts =
            super::context::l1_options_for(self.memory_root(), bot_id, exclude_shared_memory);
        let memory_root = self.memory_root().to_path_buf();
        let mut preview = self
            .run_blocking(move |s| s.effective_prompt_preview_with(&opts))
            .await?;
        super::context::compact_rendered_provenance(
            &memory_root,
            &preview.slots,
            &mut preview.rendered,
            &mut preview.l1_hash,
        );
        Ok(preview)
    }

    /// Memory v2 hybrid search (Exact / 2-char Korean + FTS5 + Bekko semantic, RRF fused, with the
    /// absolute relevance gate). The semantic lane runs only while the Bekko embedder is loaded;
    /// otherwise the Exact + FTS5 lanes answer.
    pub async fn search_hybrid(
        &self,
        req: HybridSearchV2Request,
    ) -> Result<HybridSearchV2Result, MemoryError> {
        self.maybe_schedule_background_prewarm();
        let mm = Arc::clone(&self.model_manager);
        // The query is embedded first, holding only the embedder and within the search budget; the
        // store lock never waits for the embedder (a rebuild batch, a slow worker).
        let budget = self.search_budget(req.time_budget_ms);
        let queries = vec![req.query.clone()];
        let (vectors, waited) = self.embed_queries_off_lock(mm, queries, budget).await?;
        let out = self
            .run_blocking(move |s| {
                let embedder = vectors
                    .as_ref()
                    .map(|v| v as &dyn goat2_memory::semantic::Embedder);
                s.search_v2(shrink_budget(req, budget, waited), embedder)
            })
            .await;
        // A search that found the embedding worker gone left the model ReadyUnloaded: rewarm now.
        self.maybe_schedule_background_prewarm();
        out
    }

    /// Runs a batch of hybrid searches over one document load (per-turn recall query plans).
    pub async fn search_hybrid_batch(
        &self,
        reqs: Vec<HybridSearchV2Request>,
    ) -> Result<Vec<HybridSearchV2Result>, MemoryError> {
        self.maybe_schedule_background_prewarm();
        let mm = Arc::clone(&self.model_manager);
        // One embedding call for the whole plan, bounded by its primary (largest) budget.
        let budget = reqs
            .iter()
            .map(|r| self.search_budget(r.time_budget_ms))
            .max()
            .unwrap_or_default();
        let queries = reqs.iter().map(|r| r.query.clone()).collect();
        let (vectors, waited) = self.embed_queries_off_lock(mm, queries, budget).await?;
        let default_ms = self.search_time_budget_ms;
        let out = self
            .run_blocking(move |s| {
                let reqs = reqs
                    .into_iter()
                    .map(|r| {
                        let own = Duration::from_millis(r.time_budget_ms.unwrap_or(default_ms));
                        shrink_budget(r, own, waited)
                    })
                    .collect();
                let embedder = vectors
                    .as_ref()
                    .map(|v| v as &dyn goat2_memory::semantic::Embedder);
                s.search_v2_batch(reqs, embedder)
            })
            .await;
        self.maybe_schedule_background_prewarm();
        out
    }

    /// A search request's time budget: its own, else the store default.
    fn search_budget(&self, requested_ms: Option<u64>) -> Duration {
        Duration::from_millis(requested_ms.unwrap_or(self.search_time_budget_ms))
    }

    async fn embed_queries_off_lock(
        &self,
        mm: Arc<BekkoModelManager>,
        queries: Vec<String>,
        budget: Duration,
    ) -> Result<(Option<PrecomputedQueryEmbedder>, Duration), MemoryError> {
        tokio::task::spawn_blocking(move || precompute_query_vectors(&mm, &queries, budget))
            .await
            .map_err(|e| {
                MemoryError::Io(std::io::Error::other(format!(
                    "memory query embedding worker failed: {e}"
                )))
            })
    }

    /// Registers a trusted bound peer device ID for per-device tombstone purge ACK tracking.
    pub fn register_trusted_peer(&self, peer_device_id: &str) {
        let peer = peer_device_id.trim();
        if peer.is_empty() || peer == self.device_id {
            return;
        }
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        if tracker.trusted_peers.insert(peer.to_owned()) {
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
            self.mark_status_dirty();
        }
    }

    /// Returns per-device tombstone purge ACK progress (`N/M devices`) across known trusted peers.
    pub fn tombstone_purge_progress(&self) -> Vec<TombstonePurgeProgress> {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        compute_tombstone_purge_progress(&self.memory_root, &self.device_id)
    }

    /// Shared bounded store of structured per-turn memory receipts.
    pub fn receipts(&self) -> &Arc<TurnMemoryReceiptStore> {
        &self.receipts
    }

    /// Shared unified bot-notes store and BM25/FTS5 CJK index.
    pub fn bot_notes(&self) -> &Arc<UnifiedBotNotesStore> {
        &self.bot_notes
    }

    /// Shared fact-checked dreaming consolidation engine.
    pub fn dream_engine(&self) -> &Arc<MemoryDreamEngine> {
        &self.dream
    }

    /// Binds `turn_id` as the active receipt turn for `thread_id`.
    pub fn begin_turn_receipt(&self, thread_id: &ThreadId, turn_id: impl Into<String>) {
        self.receipts.begin_turn(thread_id, turn_id);
    }

    /// Clears the active receipt turn binding for `thread_id`.
    pub fn end_turn_receipt(&self, thread_id: &ThreadId) {
        self.receipts.end_turn(thread_id);
    }

    /// Returns the recorded receipt for a specific `(thread_id, turn_id)` pair.
    pub fn turn_receipt(&self, thread_id: &ThreadId, turn_id: &str) -> Option<TurnMemoryReceipt> {
        self.receipts.receipt_for_turn(thread_id, turn_id)
    }

    /// Returns the most recently recorded turn receipt for `thread_id`.
    pub fn latest_turn_receipt(&self, thread_id: &ThreadId) -> Option<TurnMemoryReceipt> {
        self.receipts.latest_receipt(thread_id)
    }

    /// Returns all retained turn receipts for `thread_id` in chronological order.
    pub fn thread_turn_receipts(&self, thread_id: &ThreadId) -> Vec<TurnMemoryReceipt> {
        self.receipts.receipts_for_thread(thread_id)
    }

    /// Runs one bounded, fact-checked dreaming consolidation cycle against `threads`.
    pub async fn run_dream_cycle(
        &self,
        threads: &[DreamThreadInput],
        now: DateTime<Utc>,
    ) -> Result<MemoryDreamReport, MemoryError> {
        self.dream.run_cycle(self, threads, now).await
    }

    /// Returns the most recent dreaming consolidation report, if one has run.
    pub fn last_dream_report(&self) -> Option<MemoryDreamReport> {
        self.dream.last_report()
    }

    /// Spawns a safe background dreaming scheduler hooked to `source`.
    pub fn start_dream_scheduler(
        self: &Arc<Self>,
        source: Arc<dyn DreamTurnSource>,
        schedule: DreamScheduleConfig,
    ) -> DreamSchedulerHandle {
        spawn_dream_scheduler(Arc::clone(self), Arc::clone(&self.dream), source, schedule)
    }

    /// Lists a bot's authoritative standing notes and refreshes its isolated index partition.
    pub async fn list_bot_notes_unified(
        &self,
        bot_id: String,
    ) -> Result<ChannelListBotNotesResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.list_bot_notes(&bot_id))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Atomically replaces a bot's notes with optimistic concurrency and re-indexes that bot's
    /// active notes in the shared BM25/FTS5 CJK index.
    pub async fn write_bot_notes_unified(
        &self,
        bot_id: String,
        text: String,
        expected_revision: Option<String>,
    ) -> Result<ChannelListBotNotesResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || {
            store.write_bot_notes(&bot_id, &text, expected_revision.as_deref())
        })
        .await
        .map_err(|e| {
            BotNotesError::Io(std::io::Error::other(format!(
                "bot notes worker failed: {e}"
            )))
        })?
    }

    /// Searches one bot's active standing notes via the unified BM25/FTS5 CJK index with strict
    /// per-bot/per-scope isolation.
    pub async fn search_bot_notes(
        &self,
        bot_id: String,
        query: String,
        limit: usize,
    ) -> Result<BotNoteSearchResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.search_bot_notes(&bot_id, &query, limit))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Removes one bot's derived index entries without touching any other bot.
    pub async fn remove_bot_notes_index(&self, bot_id: String) -> Result<(), BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.remove_bot_index(&bot_id))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Starts the 500ms-debounced status broadcaster and periodic GC background tasks.
    /// Idempotent: calling more than once is a no-op.
    pub fn start_background(self: &Arc<Self>) {
        if self
            .background_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        // Debounced status publisher (500ms coalescing window).
        let weak = Arc::downgrade(self);
        let dirty = self.status_dirty.clone();
        tokio::spawn(async move {
            let debounce = Duration::from_millis(MEMORY_STATUS_DEBOUNCE_MS);
            loop {
                dirty.notified().await;
                tokio::time::sleep(debounce).await;
                let Some(svc) = weak.upgrade() else {
                    return;
                };
                let _ = svc.refresh_status_now().await;
            }
        });

        // Periodic GC + incremental vacuum task.
        let weak_gc = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + PERIODIC_GC_INTERVAL,
                PERIODIC_GC_INTERVAL,
            );
            loop {
                ticker.tick().await;
                let Some(svc) = weak_gc.upgrade() else {
                    return;
                };
                let _ = svc.compact().await;
            }
        });

        // Live dream stage subscriber: pushes stage transitions immediately into `status_tx`
        // (without waiting for the 500ms debounce) and triggers a full refresh when a run ends.
        let weak_stage = Arc::downgrade(self);
        let mut stage_rx = self.dream.watch_stage();
        tokio::spawn(async move {
            while stage_rx.changed().await.is_ok() {
                let stage = *stage_rx.borrow_and_update();
                let Some(svc) = weak_stage.upgrade() else {
                    return;
                };
                svc.status_tx.send_modify(|snap| {
                    snap.dream_stage = stage.map(|s| s.as_str().to_owned());
                });
                if stage.is_none() {
                    svc.mark_status_dirty();
                }
            }
        });

        // Live Bekko semantic status subscriber: reflects download progress & warm/unloaded transitions.
        let weak_sem = Arc::downgrade(self);
        let mut sem_rx = self.model_manager.watch_status();
        tokio::spawn(async move {
            while sem_rx.changed().await.is_ok() {
                let sem = sem_rx.borrow_and_update().clone();
                let Some(svc) = weak_sem.upgrade() else {
                    return;
                };
                svc.status_tx.send_modify(|snap| {
                    snap.semantic = sem;
                });
                svc.mark_status_dirty();
            }
        });

        // Bekko `a8m` idle auto-unload reaper.
        drop(
            self.model_manager
                .start_idle_reaper(BEKKO_IDLE_REAPER_INTERVAL),
        );

        // Bridge Bekko model status updates (download progress %, ReadyWarm, ReadyUnloaded,
        // Error) into the debounced MemoryStatusSnapshot feed.
        let weak_sem = Arc::downgrade(self);
        let mut sem_rx = self.model_manager.watch_status();
        tokio::spawn(async move {
            while sem_rx.changed().await.is_ok() {
                let Some(svc) = weak_sem.upgrade() else {
                    return;
                };
                svc.mark_status_dirty();
            }
        });

        // Startup prewarm / non-blocking auto-download for local semantic search.
        if self.is_enabled() && self.is_semantic_enabled() {
            if self.model_manager.is_installed_on_disk() {
                self.spawn_prewarm_and_sync_vectors();
            } else if self.auto_download_on_startup.load(Ordering::SeqCst) {
                let _ = self.spawn_background_download(false);
            }
        }
    }

    /// Current `memory_enabled` host setting.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Current `memory_sync_enabled` host setting.
    pub fn is_sync_enabled(&self) -> bool {
        self.sync_enabled.load(Ordering::Relaxed)
    }

    /// Updates live settings from `HostSettings` changes and schedules a status broadcast.
    pub fn update_settings(&self, memory_enabled: bool, memory_sync_enabled: bool) {
        let prev_en = self.enabled.swap(memory_enabled, Ordering::SeqCst);
        if !memory_enabled {
            // Callers that can refuse the change revoke first ([Self::revoke_frozen_memory]);
            // here a turn-off by any other path revokes too (this process fails closed whatever
            // the record write does).
            if prev_en && let Err(err) = self.revoke_frozen_memory() {
                tracing::warn!(%err, "memory turned off without a durable revocation record");
            }
            self.policy_generation.fetch_add(1, Ordering::SeqCst);
        }
        let prev_sync = self
            .sync_enabled
            .swap(memory_sync_enabled, Ordering::SeqCst);
        if let Some(ex) = self
            .extractor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            ex.set_memory_enabled(memory_enabled);
        }
        if prev_en != memory_enabled || prev_sync != memory_sync_enabled {
            self.mark_status_dirty();
            if !prev_sync && memory_sync_enabled {
                let _ = self
                    .sync_triggers
                    .send(SyncTrigger::SyncNow { device_id: None });
            }
        }
    }

    /// Updates all Memory v2 live host settings atomically.
    pub fn update_settings_v2(
        &self,
        memory_enabled: bool,
        memory_sync_enabled: bool,
        episodic_retention: MemoryEpisodicRetention,
        dream_enabled: bool,
        dream_require_l1_approval: bool,
        semantic_enabled: bool,
    ) {
        self.update_settings(memory_enabled, memory_sync_enabled);
        let prev_dream = self.dream_enabled.swap(dream_enabled, Ordering::SeqCst);
        let prev_approval = self
            .dream_require_l1_approval
            .swap(dream_require_l1_approval, Ordering::SeqCst);
        let prev_sem = self
            .semantic_enabled
            .swap(semantic_enabled, Ordering::SeqCst);
        let prev_ret = {
            let mut r = self
                .episodic_retention
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *r, episodic_retention)
        };
        self.model_manager.set_enabled(semantic_enabled);
        if prev_dream != dream_enabled
            || prev_approval != dream_require_l1_approval
            || prev_sem != semantic_enabled
            || prev_ret != episodic_retention
        {
            self.mark_status_dirty();
        }
    }

    /// Records a server-captured explicit memory ceiling for a thread (e.g., child/scheduled).
    /// P0-01.8: under the send fence, so writes gathered under the old ceiling finish first and
    /// none starts after; refused ([SendFenceBusy], nothing changed) when such a write does not
    /// finish within [SEND_FENCE_PAUSE_BOUND].
    pub async fn set_thread_ceiling(
        &self,
        thread_id: ThreadId,
        ceiling: MemoryAccessCeiling,
    ) -> Result<(), PolicyChangeRefused> {
        let _fence = self
            .send_fence_pause()
            .await
            .ok_or(PolicyChangeRefused::SendFenceBusy)?;
        let previous = self
            .ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&thread_id)
            .copied();
        // A changed ceiling revokes this thread's frozen blocks durably before it is stored.
        if previous.is_some_and(|p| p != ceiling) {
            self.revoke_policy_stamp(Some(&thread_id))
                .map_err(PolicyChangeRefused::NotRecorded)?;
        }
        self.ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(thread_id.clone(), ceiling);
        // A change of this thread's ceiling moves only this thread's generation: other threads'
        // memory (and their live sessions' frozen blocks) is not affected. A first ceiling is no
        // change (a check compares the ceiling itself).
        if previous.is_some_and(|p| p != ceiling) {
            *self
                .ceiling_versions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(thread_id)
                .or_default() += 1;
        }
        Ok(())
    }

    /// The host-wide memory policy generation (P0-01.8): it moves when memory is turned off.
    pub fn policy_generation(&self) -> u64 {
        self.policy_generation.load(Ordering::SeqCst)
    }

    /// Invalidate memory gathered before a capability change. The caller must hold the
    /// exclusive send fence until the changed capability has been stored.
    pub fn invalidate_capability_policy(&self) -> Result<(), String> {
        self.revoke_frozen_memory()?;
        self.policy_generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// The memory policy generation of `thread` (P0-01.8): it moves when memory is turned off or
    /// this thread's ceiling changes (both counters only grow, so their sum moves iff either
    /// does). A caller captures it before it gathers memory for a provider send and sends that
    /// memory only if it is unchanged right before the send.
    pub fn policy_generation_for(&self, thread: &ThreadId) -> u64 {
        let version = self
            .ceiling_versions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(thread)
            .copied()
            .unwrap_or(0);
        self.policy_generation.load(Ordering::SeqCst) + version
    }

    /// The current memory turn-off stamp (P0-01.8; [Self::frozen_policy_stamps]).
    pub fn withdrawal_epoch(&self) -> u64 {
        self.policy_stamps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .global
    }

    /// The stamps (turn-off, this thread's ceiling) a frozen session block of `thread` built now
    /// records (P0-01.8): it is reused for a resumed session only while both are current.
    pub fn frozen_policy_stamps(&self, thread: Option<&ThreadId>) -> (u64, u64) {
        let stamps = self.policy_stamps.lock().unwrap_or_else(|p| p.into_inner());
        let thread_stamp = thread
            .and_then(|t| stamps.threads.get(t.as_str()).copied())
            .unwrap_or(0);
        (stamps.global, thread_stamp)
    }

    /// P0-01.8: revokes every frozen session block built so far (memory is being turned off).
    /// This process stops reusing them at once; an error means the old durable record could not
    /// be removed, so after a restart they could be reused: the caller refuses the change.
    pub fn revoke_frozen_memory(&self) -> Result<(), String> {
        self.revoke_policy_stamp(None)
    }

    fn revoke_policy_stamp(&self, thread: Option<&ThreadId>) -> Result<(), String> {
        let mut stamps = self.policy_stamps.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = stamps.clone();
        match thread {
            None => next.global = fresh_stamp(next.global),
            Some(thread) => {
                let old = next.threads.get(thread.as_str()).copied().unwrap_or(0);
                next.threads
                    .insert(thread.as_str().to_owned(), fresh_stamp(old));
            }
        }
        // Moved in this process first; then the old record goes, so a crash or a failed write
        // below leaves no record, which reads as fresh random stamps (fail closed).
        *stamps = next.clone();
        let path = self.data_dir.join(WITHDRAWAL_EPOCH_FILE);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "could not replace the memory revocation record: {err}"
                ));
            }
        }
        write_policy_stamps(&self.data_dir, &next);
        Ok(())
    }

    /// P0-01.8: held shared across one provider write that carries memory, after its sender
    /// checked the policy generation under it.
    pub async fn send_fence_read(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        Arc::clone(&self.send_fence).read_owned().await
    }

    /// Take a policy read permit without waiting behind a pending revocation.
    pub fn try_send_fence_read(&self) -> Option<tokio::sync::OwnedRwLockReadGuard<()>> {
        Arc::clone(&self.send_fence).try_read_owned().ok()
    }

    /// P0-01.8: held exclusively by a memory-off or ceiling change around storing it, so writes
    /// gathered under the old policy finish first and none starts after. None = a write admitted
    /// before did not finish within [SEND_FENCE_PAUSE_BOUND]: the caller must refuse the change
    /// (a write that is admitted may still deliver, so going on unfenced would break the fence).
    pub async fn send_fence_pause(&self) -> Option<tokio::sync::OwnedRwLockWriteGuard<()>> {
        tokio::time::timeout(
            SEND_FENCE_PAUSE_BOUND,
            Arc::clone(&self.send_fence).write_owned(),
        )
        .await
        .ok()
    }

    /// Returns the launch ceiling for `thread_id` (explicit if captured, else `KindDefault`).
    pub fn thread_ceiling(&self, thread_id: &ThreadId) -> LaunchMemoryCeiling {
        match self
            .ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(thread_id)
            .copied()
        {
            Some(c) => LaunchMemoryCeiling::Explicit(c),
            None => LaunchMemoryCeiling::KindDefault,
        }
    }

    /// Subscribes to debounced [`MemoryStatusSnapshot`] updates.
    pub fn watch_status(&self) -> watch::Receiver<MemoryStatusSnapshot> {
        self.status_tx.subscribe()
    }

    /// Subscribes to local-write and `sync_now` triggers.
    pub fn subscribe_sync_triggers(&self) -> broadcast::Receiver<SyncTrigger> {
        self.sync_triggers.subscribe()
    }

    /// Requests an immediate Pen 2 sync sweep (for all peers or a specific `device_id`).
    pub fn request_sync_now(&self, device_id: Option<String>) {
        let _ = self.sync_triggers.send(SyncTrigger::SyncNow { device_id });
    }

    /// Marks status dirty so the 500ms-debounced publisher broadcasts an updated snapshot.
    pub fn mark_status_dirty(&self) {
        self.status_dirty.notify_one();
    }

    #[cfg(test)]
    fn set_after_blocking_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self
            .after_blocking_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = hook;
    }

    async fn run_blocking<F, T>(&self, f: F) -> Result<T, MemoryError>
    where
        F: FnOnce(&mut MemoryStore) -> Result<T, MemoryError> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.store.clone();
        #[cfg(test)]
        let after_blocking_hook = self
            .after_blocking_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        tokio::task::spawn_blocking(move || {
            let res = {
                let mut guard = store.lock().unwrap_or_else(|p| p.into_inner());
                f(&mut guard)
            };
            #[cfg(test)]
            if let Some(hook) = after_blocking_hook {
                hook();
            }
            res
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(format!("memory worker failed: {e}"))))?
    }

    pub async fn device_id(&self) -> Result<String, MemoryError> {
        self.run_blocking(|s| Ok(s.device_id().to_owned())).await
    }

    pub async fn refresh_status_now(&self) -> Result<MemoryStatusSnapshot, MemoryError> {
        let en = self.is_enabled();
        let sync_en = self.is_sync_enabled();
        let (mut snap, vec_chunks) = self
            .run_blocking(move |s| {
                let snap = s.status_snapshot(en, sync_en)?;
                let vec_chunks = s.vector_index().chunk_count();
                Ok((snap, vec_chunks))
            })
            .await?;

        let leader = self.dream.leader_status().await;
        let dream = Arc::clone(&self.dream);
        let root_for_git = self.memory_root.clone();
        let (cursor, pending_l1_approval, has_git_dir) = tokio::task::spawn_blocking(move || {
            let cursor = dream.cursor_store().load().unwrap_or_default();
            let pending = dream.pending_l1_approval().ok().flatten();
            let has_git = root_for_git.join(".git").exists();
            (cursor, pending, has_git)
        })
        .await
        .map_err(|e| {
            MemoryError::Io(std::io::Error::other(format!(
                "memory status metadata worker failed: {e}"
            )))
        })?;

        let mut semantic = self.model_manager.status();
        semantic.indexed_chunks = vec_chunks;
        semantic.last_built_at = snap.semantic.last_built_at.clone();

        let last_completed_report_at = self
            .dream
            .last_report()
            .filter(|r| r.status == MemoryDreamStatus::Completed)
            .map(|r| r.finished_at);
        let dream_last_run_at = match (cursor.last_dream_at, last_completed_report_at) {
            (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        snap.memory_root_path = self.memory_root.display().to_string();
        snap.semantic = semantic;
        snap.episodic_retention = self.episodic_retention();
        snap.dream_enabled = self.is_dream_enabled();
        snap.dream_require_l1_approval = self.dream_require_l1_approval();
        snap.dream_leader_device = leader.leader_device;
        snap.dream_pending_sessions = cursor.completed_sessions_since_dream;
        snap.dream_last_run_at = dream_last_run_at;
        snap.dream_stage = self.dream.current_stage().map(|s| s.as_str().to_owned());
        snap.has_git_dir = has_git_dir;
        snap.pending_l1_approval = pending_l1_approval;
        snap.tombstone_purge_progress = self.tombstone_purge_progress();

        self.status_tx.send_replace(snap.clone());
        Ok(snap)
    }

    pub async fn list_files(
        &self,
        prefix: Option<String>,
        include_conflicts: bool,
    ) -> Result<Vec<MemoryFileEntry>, MemoryError> {
        let mut files = self
            .run_blocking(move |s| s.list_files(prefix.as_deref(), include_conflicts))
            .await?;
        let resolver = self
            .label_resolver
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(resolver) = resolver {
            super::labels::apply_host_labels(&mut files, resolver.as_ref());
        }
        Ok(files)
    }

    pub async fn read_file(
        &self,
        path: String,
        include_history: bool,
    ) -> Result<MemoryFileDocument, MemoryError> {
        self.run_blocking(move |s| s.read_file(&path, include_history))
            .await
    }

    pub async fn write_file(&self, req: EditRequest) -> Result<MemoryEditResult, MemoryError> {
        self.write_file_v2(req, WriteV2Options::default())
            .await
            .map(|(res, _)| res)
    }

    /// Writes through `MemoryStore::write_file_v2` (history options, pinned pre-images, and the
    /// typed `.history/runs.jsonl` record), then updates watcher tracking post-I/O and notifies sync links.
    pub async fn write_file_v2(
        &self,
        req: EditRequest,
        opts: WriteV2Options,
    ) -> Result<(MemoryEditResult, Option<MemoryHistoryRun>), MemoryError> {
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let out = s.write_file_v2(req, opts)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_sync_from_disk(&out.0.path);
                }
                Ok(out)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    fn watcher_handle(&self) -> Option<Arc<MemoryWatcherHandle>> {
        self.watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Writes the files of one page family in order under one store lock. Every member's hash is
    /// checked before the first write, so no other store write (sync apply, edit, forget, revert)
    /// can land between the check and the writes. A member that matches neither its base nor its
    /// new hash fails the whole family with `Conflict` before anything is written; a member
    /// already at its new hash is skipped (recovery); a write error stops the family there, so
    /// later members (which only lose lines to earlier ones) stay untouched. The result has one
    /// entry per member reached, in order.
    pub async fn write_family_v2(
        &self,
        writes: Vec<FamilyWrite>,
        opts: WriteV2Options,
    ) -> Result<Vec<Result<FamilyWriteOutcome, MemoryError>>, MemoryError> {
        let watcher = self.watcher_handle();
        let out = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                apply_family_writes(s, writes, &opts, |path| {
                    if let Some(guard) = mutation.as_ref() {
                        guard.record_sync_from_disk(path);
                    }
                })
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(out)
    }

    /// Runs `f` against the store synchronously (for callbacks already off the async runtime).
    fn with_store<R>(
        &self,
        f: impl FnOnce(&mut MemoryStore) -> Result<R, MemoryError>,
    ) -> Result<R, MemoryError> {
        let mut guard = self.store.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut guard)
    }

    pub async fn remember(
        &self,
        req: RememberRequest,
    ) -> Result<MemoryRememberResult, MemoryError> {
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let out = s.remember(req)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_sync_from_disk(&out.path);
                }
                Ok(out)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    pub async fn forget(&self, req: ForgetRequest) -> Result<MemoryForgetResult, MemoryError> {
        self.forget_with_bot_scope(req, None, false).await
    }

    /// Executes a permanent forget, optionally constraining private `bots/*` purging to
    /// `allowed_bot_id` (or none when `restrict_bots` is true and `allowed_bot_id` is `None`),
    /// then scrubs all in-RAM and on-disk turn receipts across every thread.
    pub async fn forget_with_bot_scope(
        &self,
        req: ForgetRequest,
        allowed_bot_id: Option<String>,
        restrict_bots: bool,
    ) -> Result<MemoryForgetResult, MemoryError> {
        let forgotten_memory_id = req.memory_id.clone();
        let forgotten_sentence = req.sentence.clone();
        let watcher = self.watcher_handle();
        let (res, local_seq) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = if restrict_bots {
                    let bot_scope = match allowed_bot_id.as_deref() {
                        Some(bid) => goat2_memory::forget::BotPurgeScope::OnlyBot(bid),
                        None => goat2_memory::forget::BotPurgeScope::None,
                    };
                    s.forget_with_bot_scope(req, bot_scope)?
                } else {
                    s.forget(req)?
                };
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&res.updated_files, &res.removed_files);
                }
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq))
            })
            .await?;
        if !res.noop || forgotten_memory_id.is_some() || forgotten_sentence.is_some() {
            let receipts = Arc::clone(&self.receipts);
            let removed = res.removed_files.clone();
            let updated = res.updated_files.clone();
            let _ = tokio::task::spawn_blocking(move || {
                receipts.scrub_forgotten_all_threads(
                    forgotten_memory_id.as_deref(),
                    forgotten_sentence.as_deref(),
                    &removed,
                    &updated,
                );
            })
            .await;
        }
        // Track per-device tombstone purge ACK starting with local device ACKed.
        if !res.tombstone_id.is_empty() {
            self.register_tombstone_for_ack(&res.tombstone_id, &self.device_id, local_seq);
        }
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    /// Prunes expired episodic shards (both shared and per-bot) into provenance stubs, appends
    /// Pen 2 `sync_db` tombstones + stub puts, suppresses watcher self-echo, scrubs persisted
    /// turn receipts referencing pruned shards, and triggers sync.
    pub async fn prune_expired_episodic(
        &self,
        retention: MemoryEpisodicRetention,
        now: DateTime<Utc>,
    ) -> Result<goat2_memory::PruneExpiredEpisodicResult, MemoryError> {
        let watcher = self.watcher_handle();
        let (res, local_seq) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = s.prune_expired_episodic(retention, now)?;
                if res.pruned_shards > 0
                    && let Some(guard) = mutation.as_ref()
                {
                    guard.record_batch(&res.modified_paths, &[]);
                }
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq))
            })
            .await?;
        if res.pruned_shards > 0 {
            let receipts = Arc::clone(&self.receipts);
            let modified = res.modified_paths.clone();
            let _ = tokio::task::spawn_blocking(move || {
                receipts.scrub_forgotten_all_threads(None, None, &[], &modified);
            })
            .await;
            for tid in &res.tombstone_ids {
                self.register_tombstone_for_ack(tid, &self.device_id, local_seq);
            }
            self.mark_status_dirty();
            let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        }
        Ok(res)
    }

    pub async fn search(&self, req: SearchRequest) -> Result<MemorySearchResult, MemoryError> {
        self.run_blocking(move |s| s.search(req)).await
    }

    pub async fn read_sources(&self, path: String) -> Result<MemorySourceResult, MemoryError> {
        self.run_blocking(move |s| s.read_sources(&path)).await
    }

    pub async fn compact(&self) -> Result<MemoryCompactResult, MemoryError> {
        let now = now_unix_ms();
        let res = self.run_blocking(move |s| s.gc_and_compact(now)).await?;
        self.mark_status_dirty();
        Ok(res)
    }

    pub async fn rebuild_index(&self) -> Result<MemoryRebuildIndexResult, MemoryError> {
        self.rebuild_fts_and_vectors().await.map(|(fts, _)| fts)
    }

    pub async fn build_l1_context_block(&self) -> Result<Option<String>, MemoryError> {
        self.run_blocking(|s| s.build_l1_context_block()).await
    }

    // ---- Sync primitives used by memory/peer.rs and memory/links.rs ----

    pub async fn sync_hello_state(
        &self,
    ) -> Result<(String, MemoryVersionVector, MemoryVersionVector, bool), MemoryError> {
        self.run_blocking(|s| {
            Ok((
                s.device_id().to_owned(),
                s.version_vector()?,
                s.floor_vector()?,
                s.snapshot_needed()?,
            ))
        })
        .await
    }

    pub async fn ops_since(
        &self,
        peer_vector: MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        self.run_blocking(move |s| s.ops_since(&peer_vector, max_ops, max_bytes))
            .await
    }

    pub async fn apply_remote_ops(
        &self,
        ops: Vec<MemorySyncOp>,
    ) -> Result<(ApplyBatchOutcome, MemoryVersionVector), MemoryError> {
        let now = now_unix_ms();
        struct RemoteForgetTarget {
            tombstone_id: String,
            origin: String,
            seq: u64,
            memory_id: Option<String>,
            sentence: Option<String>,
            path: Option<String>,
        }
        let forget_targets: Vec<RemoteForgetTarget> = ops
            .iter()
            .filter(|op| op.kind == MemoryOpKind::Forget)
            .filter_map(|op| {
                op.forget_target.as_ref().map(|ft| RemoteForgetTarget {
                    tombstone_id: ft.tombstone_id.clone(),
                    origin: op.origin.clone(),
                    seq: op.seq,
                    memory_id: ft.memory_id.clone(),
                    sentence: ft.sentence.clone(),
                    path: ft.path.clone(),
                })
            })
            .collect();
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let outcome = s.apply_remote_ops(&ops, now)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&outcome.written_paths, &outcome.removed_paths);
                }
                let vec = s.version_vector()?;
                Ok((outcome, vec))
            })
            .await?;
        if !forget_targets.is_empty() {
            let receipts = Arc::clone(&self.receipts);
            let mut removed = res.0.removed_paths.clone();
            let updated = res.0.written_paths.clone();
            let selectors: Vec<(Option<String>, Option<String>)> = forget_targets
                .iter()
                .map(|ft| {
                    if let Some(ref p) = ft.path {
                        removed.push(p.clone());
                    }
                    (ft.memory_id.clone(), ft.sentence.clone())
                })
                .collect();
            let _ = tokio::task::spawn_blocking(move || {
                for (mem_id, sent) in &selectors {
                    receipts.scrub_forgotten_all_threads(
                        mem_id.as_deref(),
                        sent.as_deref(),
                        &removed,
                        &updated,
                    );
                }
            })
            .await;
        }
        for ft in forget_targets {
            self.register_tombstone_for_ack(&ft.tombstone_id, &ft.origin, ft.seq);
            self.record_peer_tombstone_ack_for_id(&ft.tombstone_id, &ft.origin);
        }
        self.mark_status_dirty();
        Ok(res)
    }

    pub async fn record_peer_ack(
        &self,
        peer_device_id: String,
        node_id: Option<String>,
        name: Option<String>,
        vector: MemoryVersionVector,
    ) -> Result<GcOutcome, MemoryError> {
        let now = now_unix_ms();
        let peer_for_ack = peer_device_id.clone();
        let vector_for_ack = vector.clone();
        let res = self
            .run_blocking(move |s| {
                s.record_peer_ack(
                    &peer_device_id,
                    node_id.as_deref(),
                    name.as_deref(),
                    &vector,
                    now,
                )
            })
            .await?;
        self.advance_tombstone_acks_from_vector(&peer_for_ack, &vector_for_ack);
        self.mark_status_dirty();
        Ok(res)
    }

    pub async fn set_peer_state(
        &self,
        peer_device_id: String,
        node_id: Option<String>,
        name: Option<String>,
        state: MemorySyncPeerState,
        last_error: Option<String>,
    ) -> Result<(), MemoryError> {
        let now = now_unix_ms();
        self.run_blocking(move |s| {
            s.upsert_peer_status(
                &peer_device_id,
                node_id.as_deref(),
                name.as_deref(),
                state,
                now,
                last_error.as_deref(),
            )
        })
        .await?;
        self.mark_status_dirty();
        Ok(())
    }

    pub async fn build_snapshot(
        &self,
        max_chunk_bytes: usize,
    ) -> Result<Vec<MemorySnapshotChunkData>, MemoryError> {
        self.run_blocking(move |s| s.build_snapshot(max_chunk_bytes))
            .await
    }

    pub async fn apply_snapshot(
        &self,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
        is_final: bool,
    ) -> Result<MemoryVersionVector, MemoryError> {
        let now = now_unix_ms();
        struct SnapshotTombstoneInfo {
            tombstone_id: String,
            origin: String,
            seq: u64,
            memory_id: Option<String>,
            sentence: Option<String>,
            path: Option<String>,
        }
        let snapshot_tombstones: Vec<SnapshotTombstoneInfo> = forgotten_lines
            .iter()
            .filter_map(|line| {
                let val: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
                let tid = val.get("tombstoneId")?.as_str()?.trim().to_owned();
                if tid.is_empty() {
                    return None;
                }
                let origin = val
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&self.device_id)
                    .to_owned();
                let seq = vector.get(&origin);
                let memory_id = val
                    .get("memoryId")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let sentence = val
                    .get("sentence")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let path = val.get("path").and_then(|v| v.as_str()).map(str::to_owned);
                Some(SnapshotTombstoneInfo {
                    tombstone_id: tid,
                    origin,
                    seq,
                    memory_id,
                    sentence,
                    path,
                })
            })
            .collect();
        let watcher = self.watcher_handle();
        let (outcome, vec) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let outcome =
                    s.apply_snapshot_chunk(&files, &forgotten_lines, &vector, is_final, now)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&outcome.written_paths, &outcome.removed_paths);
                }
                let vec = s.version_vector()?;
                Ok((outcome, vec))
            })
            .await?;
        if !snapshot_tombstones.is_empty() {
            let receipts = Arc::clone(&self.receipts);
            let mut removed = outcome.removed_paths.clone();
            let updated = outcome.written_paths.clone();
            let selectors: Vec<(Option<String>, Option<String>)> = snapshot_tombstones
                .iter()
                .map(|st| {
                    if let Some(ref p) = st.path {
                        removed.push(p.clone());
                    }
                    (st.memory_id.clone(), st.sentence.clone())
                })
                .collect();
            let _ = tokio::task::spawn_blocking(move || {
                for (mem_id, sent) in &selectors {
                    receipts.scrub_forgotten_all_threads(
                        mem_id.as_deref(),
                        sent.as_deref(),
                        &removed,
                        &updated,
                    );
                }
            })
            .await;
        }
        // Only register the newest bounded window of snapshot tombstones for ACK tracking so
        // historical snapshots never flood `.sync/tombstone_acks.json` or status frames.
        let register_start = snapshot_tombstones
            .len()
            .saturating_sub(MAX_TRACKED_TOMBSTONES);
        for st in &snapshot_tombstones[register_start..] {
            self.register_tombstone_for_ack(&st.tombstone_id, &st.origin, st.seq);
            if st.origin != self.device_id {
                self.record_peer_tombstone_ack_for_id(&st.tombstone_id, &st.origin);
            }
        }
        if is_final {
            self.mark_status_dirty();
        }
        Ok(vec)
    }
}

const WITHDRAWAL_EPOCH_FILE: &str = "memory_policy_stamps.json";

/// P0-01.8: the durable revocation record ([MemoryService::frozen_policy_stamps]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct PolicyStamps {
    global: u64,
    /// Thread id -> stamp, for threads whose ceiling changed.
    threads: HashMap<String, u64>,
}

/// A random stamp other than `old` (and other than 0, the stamp of a thread never changed).
fn fresh_stamp(old: u64) -> u64 {
    loop {
        let stamp: u64 = rand::random();
        if stamp != old && stamp != 0 {
            return stamp;
        }
    }
}

/// P0-01.8: the persisted revocation record; a missing or unreadable one reads as fresh random
/// stamps (no frozen block persisted before matches them), which is then recorded.
fn read_policy_stamps(data_dir: &Path) -> PolicyStamps {
    let read = std::fs::read_to_string(data_dir.join(WITHDRAWAL_EPOCH_FILE))
        .ok()
        .and_then(|s| serde_json::from_str::<PolicyStamps>(&s).ok());
    match read {
        Some(stamps) => stamps,
        None => {
            let stamps = PolicyStamps {
                global: fresh_stamp(0),
                threads: HashMap::new(),
            };
            write_policy_stamps(data_dir, &stamps);
            stamps
        }
    }
}

/// P0-01.8: writes the revocation record (temp file, sync, rename). A failure leaves no record
/// (the caller removed the old one first), which reads as fresh stamps: logged, never fail open.
fn write_policy_stamps(data_dir: &Path, stamps: &PolicyStamps) {
    use std::io::Write as _;
    let path = data_dir.join(WITHDRAWAL_EPOCH_FILE);
    let tmp = data_dir.join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp"));
    let written = std::fs::create_dir_all(data_dir)
        .and_then(|()| serde_json::to_vec(stamps).map_err(std::io::Error::other))
        .and_then(|bytes| {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(err) = written {
        tracing::warn!(%err, "failed to record the memory revocation stamps");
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

// ---------------------------------------------------------------------------
// History Runs Ledger (.history/runs.jsonl), 3-Way Reverse Merge & Tombstone ACKs
// ---------------------------------------------------------------------------

impl MemoryService {
    fn register_tombstone_for_ack(&self, tombstone_id: &str, origin_device: &str, seq: u64) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        let entry = tracker
            .tombstones
            .entry(tombstone_id.to_owned())
            .or_insert_with(|| TombstoneAckEntry {
                tombstone_id: tombstone_id.to_owned(),
                origin_device: origin_device.to_owned(),
                required_seq: seq,
                recorded_at_ms: now_unix_ms(),
                acked_devices: BTreeSet::new(),
            });
        entry.acked_devices.insert(self.device_id.clone());
        prune_tombstone_acks(&mut tracker, &self.device_id);
        let _ = save_tombstone_acks(&self.memory_root, &tracker);
    }

    fn record_peer_tombstone_ack_for_id(&self, tombstone_id: &str, peer_device: &str) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        if peer_device != self.device_id {
            tracker.trusted_peers.insert(peer_device.to_owned());
        }
        if let Some(entry) = tracker.tombstones.get_mut(tombstone_id) {
            entry.acked_devices.insert(peer_device.to_owned());
            prune_tombstone_acks(&mut tracker, &self.device_id);
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
        }
    }

    fn advance_tombstone_acks_from_vector(&self, peer_device: &str, vector: &MemoryVersionVector) {
        let _guard = self
            .tombstone_ack_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut tracker = load_tombstone_acks(&self.memory_root, &self.device_id);
        let mut changed = false;
        if peer_device != self.device_id && tracker.trusted_peers.insert(peer_device.to_owned()) {
            changed = true;
        }
        for entry in tracker.tombstones.values_mut() {
            if vector.get(&entry.origin_device) >= entry.required_seq
                && entry.acked_devices.insert(peer_device.to_owned())
            {
                changed = true;
            }
        }
        if changed {
            prune_tombstone_acks(&mut tracker, &self.device_id);
            let _ = save_tombstone_acks(&self.memory_root, &tracker);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TombstoneAckEntry {
    tombstone_id: String,
    origin_device: String,
    required_seq: u64,
    #[serde(default)]
    recorded_at_ms: u64,
    #[serde(default)]
    acked_devices: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TombstoneAckFile {
    #[serde(default)]
    trusted_peers: BTreeSet<String>,
    #[serde(default)]
    tombstones: BTreeMap<String, TombstoneAckEntry>,
}

fn compute_tombstone_purge_progress(
    memory_root: &Path,
    local_device: &str,
) -> Vec<TombstonePurgeProgress> {
    let tracker = load_tombstone_acks(memory_root, local_device);
    let mut all_devices: BTreeSet<String> = tracker.trusted_peers.clone();
    all_devices.insert(local_device.to_owned());
    let total = u32::try_from(all_devices.len()).unwrap_or(u32::MAX);

    let mut ranked: Vec<(bool, u64, TombstonePurgeProgress)> = tracker
        .tombstones
        .values()
        .map(|entry| {
            let acked: Vec<String> = entry.acked_devices.iter().cloned().collect();
            let pending: Vec<String> = all_devices
                .iter()
                .filter(|d| !entry.acked_devices.contains(*d))
                .cloned()
                .collect();
            let is_complete = pending.is_empty();
            (
                is_complete,
                entry.recorded_at_ms,
                TombstonePurgeProgress {
                    tombstone_id: entry.tombstone_id.clone(),
                    acked_devices: acked,
                    total_devices: total,
                    pending_devices: pending,
                },
            )
        })
        .collect();

    // Bound wire payload: keep pending (un-acked) tombstones first, ordered newest-first by
    // `recorded_at_ms`, then newest completed ones.
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.tombstone_id.cmp(&b.2.tombstone_id))
    });
    ranked
        .into_iter()
        .take(MAX_WIRE_TOMBSTONE_PURGE_PROGRESS)
        .map(|(_, _, item)| item)
        .collect()
}

fn prune_tombstone_acks(tracker: &mut TombstoneAckFile, local_device: &str) {
    if tracker.tombstones.len() <= MAX_TRACKED_TOMBSTONES {
        return;
    }
    let mut all_devices: BTreeSet<String> = tracker.trusted_peers.clone();
    all_devices.insert(local_device.to_owned());

    // First evict oldest fully-acked tombstones by `recorded_at_ms`.
    let mut fully_acked: Vec<(u64, String)> = tracker
        .tombstones
        .iter()
        .filter(|(_, entry)| all_devices.iter().all(|d| entry.acked_devices.contains(d)))
        .map(|(id, entry)| (entry.recorded_at_ms, id.clone()))
        .collect();
    fully_acked.sort();
    for (_, id) in fully_acked {
        if tracker.tombstones.len() <= MAX_TRACKED_TOMBSTONES {
            break;
        }
        tracker.tombstones.remove(&id);
    }

    // If still above cap (e.g. massive backlog of un-acked tombstones), evict oldest entries.
    while tracker.tombstones.len() > MAX_TRACKED_TOMBSTONES {
        let Some(oldest) = tracker
            .tombstones
            .iter()
            .min_by(|(id_a, a), (id_b, b)| {
                a.recorded_at_ms
                    .cmp(&b.recorded_at_ms)
                    .then_with(|| id_a.cmp(id_b))
            })
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        tracker.tombstones.remove(&oldest);
    }
}

fn load_tombstone_acks(memory_root: &Path, local_device: &str) -> TombstoneAckFile {
    let Ok(abs) = resolve_no_symlinks(memory_root, Path::new(TOMBSTONE_ACKS_REL_PATH)) else {
        return TombstoneAckFile::default();
    };
    let mut parsed: TombstoneAckFile = fs::read_to_string(&abs)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    for entry in parsed.tombstones.values_mut() {
        entry.acked_devices.insert(local_device.to_owned());
    }
    parsed
}

fn save_tombstone_acks(memory_root: &Path, tracker: &TombstoneAckFile) -> Result<(), MemoryError> {
    let abs = resolve_no_symlinks(memory_root, Path::new(TOMBSTONE_ACKS_REL_PATH))?;
    let bytes = serde_json::to_vec_pretty(tracker)?;
    atomic_write_service_file(&abs, &bytes)
}

fn atomic_write_service_file(abs: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(abs)
        && meta.file_type().is_symlink()
    {
        return Err(MemoryError::SymlinkRefused {
            path: abs.display().to_string(),
        });
    }
    let parent = abs.parent().ok_or_else(|| MemoryError::InvalidPath {
        path: abs.display().to_string(),
        reason: "missing parent directory".to_owned(),
    })?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".tmp.{}", Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, abs)?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(MemoryError::Io(err));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        Caller, MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
        MemorySearchArgs, SurfaceResult,
    };
    use crate::memory::context::session_memory_block_with_receipt;
    use crate::memory::dream::{DreamTurn, DreamTurnRole};
    use crate::memory::mcp;
    use crate::memory::receipts::to_turn_memory_envelope;
    use goat2_contracts::{MemoryDreamStatus, MemoryScope, RunId, ThreadKind, TurnMemoryEntryKind};

    fn test_caller(thread_id: &str, run_id: &str) -> Caller {
        Caller {
            thread_id: ThreadId::new(thread_id),
            run_id: RunId::new(run_id),
            process_generation: 1,
            kind: ThreadKind::User,
        }
    }

    /// P0-01.8: the policy generation moves on every turn-off of memory (also a repeated one:
    /// review r1 P1, the host setting and the service can drift apart under concurrent updates)
    /// and when a thread's ceiling changes, and only then (turning memory on or re-setting the
    /// same ceiling withdraws nothing already gathered).
    #[tokio::test]
    async fn the_policy_generation_moves_only_when_memory_is_withdrawn_or_a_ceiling_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");
        let thread = ThreadId::new("ceiling-thread");
        let g0 = svc.policy_generation();
        svc.update_settings(true, true);
        assert_eq!(svc.policy_generation(), g0, "on stays on");
        svc.update_settings(false, false);
        let g1 = svc.policy_generation();
        assert_ne!(g1, g0, "turned off");
        svc.update_settings(false, false);
        let g1b = svc.policy_generation();
        assert_ne!(g1b, g1, "turned off again while it reads off");
        svc.update_settings(true, false);
        assert_eq!(svc.policy_generation(), g1b, "turned on");
        // A thread's ceiling moves that thread's generation only (goat2_p0_run_lifecycle review:
        // every child launch records a ceiling for its new thread).
        let other = ThreadId::new("other-thread");
        let g1 = svc.policy_generation_for(&thread);
        let other_g1 = svc.policy_generation_for(&other);
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
            .await
            .unwrap();
        assert_eq!(
            svc.policy_generation_for(&thread),
            g1,
            "first ceiling: no change"
        );
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
            .await
            .unwrap();
        assert_eq!(svc.policy_generation_for(&thread), g1, "same ceiling");
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        let g2 = svc.policy_generation_for(&thread);
        assert_ne!(g2, g1, "ceiling changed");
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
            .await
            .unwrap();
        assert_ne!(svc.policy_generation_for(&thread), g2, "changed back");
        assert_eq!(svc.policy_generation_for(&other), other_g1, "other threads");
        assert_eq!(svc.policy_generation(), g1b, "host-wide generation");
        svc.update_settings(false, false);
        assert_ne!(
            svc.policy_generation_for(&other),
            other_g1,
            "memory off moves every thread"
        );
    }

    /// P0-01.8: every turn-off moves the durable withdrawal epoch, which a reopened service reads
    /// back (a frozen block built before a turn-off is never reused, also after a restart).
    #[tokio::test]
    async fn the_withdrawal_epoch_moves_on_every_turn_off_and_survives_a_reopen() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");
        let e0 = svc.withdrawal_epoch();
        svc.update_settings(true, false);
        assert_eq!(svc.withdrawal_epoch(), e0, "on stays on");
        svc.set_thread_ceiling(ThreadId::new("t"), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        assert_eq!(svc.withdrawal_epoch(), e0, "a ceiling is checked by value");
        svc.update_settings(false, false);
        let e1 = svc.withdrawal_epoch();
        assert_ne!(e1, e0);
        drop(svc);
        let reopened = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("reopen service");
        assert_eq!(reopened.withdrawal_epoch(), e1);
    }

    /// A Codex conversation of `thread` whose frozen L1 (built under the current policy) is
    /// persisted in its session sidecar, as the actor does at an engine start.
    async fn persisted_frozen_sidecar(
        svc: &MemoryService,
        thread: &ThreadId,
        frozen: Option<crate::memory::context::FrozenL1Context>,
    ) -> (
        goat2_contracts::EngineRef,
        crate::memory::context::FrozenL1Context,
    ) {
        let frozen = match frozen {
            Some(frozen) => frozen,
            None => {
                let mut opts = crate::memory::context::SessionMemoryOptions::for_thread(
                    svc.is_enabled(),
                    ThreadKind::User,
                    svc.thread_ceiling(thread),
                );
                opts.thread_id = Some(thread.clone());
                crate::memory::context::build_frozen_session_l1(svc, &opts)
                    .await
                    .expect("frozen L1")
            }
        };
        let engine_ref = goat2_contracts::EngineRef {
            driver: goat2_contracts::EngineDriver::Codex,
            id: "conv-1".into(),
        };
        let path = svc.memory_root().join(".sessions").join(format!(
            "{}.json",
            goat2_memory::paths::sanitize_slug(thread.as_str())
        ));
        let _ = std::fs::remove_file(&path);
        crate::memory::context::persist_session_memory_state(
            svc.memory_root().to_path_buf(),
            thread.clone(),
            crate::memory::context::PersistedSessionMemoryState {
                engine_ref: engine_ref.clone(),
                frozen_l1: Some(frozen.clone()),
                provided_receipt_recorded: false,
                recalled_chunks: Vec::new(),
                recalled_turns_count: 0,
                last_user_message: None,
            },
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !path.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("sidecar written");
        (engine_ref, frozen)
    }

    /// Whether a resumed session of `thread` would reuse its persisted frozen L1 now.
    async fn frozen_reusable(
        svc: &MemoryService,
        thread: &ThreadId,
        engine_ref: &goat2_contracts::EngineRef,
    ) -> bool {
        let effective = svc
            .thread_ceiling(thread)
            .resolve(svc.is_enabled(), &ThreadKind::User);
        crate::memory::context::load_resumed_session_memory_state(
            svc, thread, engine_ref, false, effective,
        )
        .await
        .is_some_and(|state| state.frozen_l1.is_some())
    }

    fn open_with_user_md(dir: &Path) -> Arc<MemoryService> {
        let svc =
            MemoryService::open(dir.to_path_buf(), "dev-test", true, false).expect("open service");
        std::fs::write(svc.memory_root().join("USER.md"), "- Prefers Rust.\n").unwrap();
        svc
    }

    /// P0-01.8 (review R2 P1): turning memory off revokes every frozen block built before it,
    /// durably and failing closed: after a restart the block is not reused when the revocation
    /// record is missing, corrupt, or could not be written.
    #[tokio::test]
    async fn a_frozen_block_from_before_a_turn_off_is_never_reused_after_a_restart() {
        for case in ["recorded", "missing", "corrupt", "write_failed"] {
            let dir = tempfile::tempdir().expect("tempdir");
            let thread = ThreadId::new("restart-thread");
            let svc = open_with_user_md(dir.path());
            let (engine_ref, _) = persisted_frozen_sidecar(&svc, &thread, None).await;
            assert!(
                frozen_reusable(&svc, &thread, &engine_ref).await,
                "{case}: baseline"
            );
            let record = dir.path().join(WITHDRAWAL_EPOCH_FILE);
            if case == "write_failed" {
                std::fs::create_dir_all(dir.path().join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp")))
                    .unwrap();
                std::fs::write(
                    dir.path()
                        .join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp"))
                        .join("x"),
                    "x",
                )
                .unwrap();
            }
            svc.update_settings(false, false);
            svc.update_settings(true, false);
            assert!(
                !frozen_reusable(&svc, &thread, &engine_ref).await,
                "{case}: in process"
            );
            drop(svc);
            match case {
                "missing" => {
                    let _ = std::fs::remove_file(&record);
                }
                "corrupt" => std::fs::write(&record, "not a record").unwrap(),
                _ => {}
            }
            let reopened = open_with_user_md(dir.path());
            assert!(
                !frozen_reusable(&reopened, &thread, &engine_ref).await,
                "{case}: a block from before memory was turned off was reused after a restart"
            );
        }
    }

    /// P0-01.8 (review R2 P1): a revocation that cannot replace the durable record is refused
    /// (the caller refuses the memory-off or ceiling change; this process stops reusing the
    /// blocks anyway).
    #[tokio::test]
    async fn a_revocation_that_cannot_be_recorded_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let thread = ThreadId::new("unrecorded-thread");
        let svc = open_with_user_md(dir.path());
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        let (engine_ref, _) = persisted_frozen_sidecar(&svc, &thread, None).await;
        // The record cannot be removed: a non-empty directory sits where it goes.
        let record = dir.path().join(WITHDRAWAL_EPOCH_FILE);
        let _ = std::fs::remove_file(&record);
        std::fs::create_dir_all(&record).unwrap();
        std::fs::write(record.join("x"), "x").unwrap();
        assert!(svc.revoke_frozen_memory().is_err());
        assert!(matches!(
            svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
                .await,
            Err(PolicyChangeRefused::NotRecorded(_))
        ));
        assert_eq!(
            svc.thread_ceiling(&thread),
            LaunchMemoryCeiling::Explicit(MemoryAccessCeiling::Read),
            "the refused ceiling change changed nothing"
        );
        assert!(
            !frozen_reusable(&svc, &thread, &engine_ref).await,
            "in process"
        );
    }

    /// P0-01.8 (review R2 P1): a ceiling that changes and comes back (Read -> None -> Read)
    /// revokes the blocks built before, also one an old session writes late, and also after a
    /// restart.
    #[tokio::test]
    async fn a_ceiling_that_changes_and_comes_back_revokes_older_frozen_blocks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let thread = ThreadId::new("aba-thread");
        let svc = open_with_user_md(dir.path());
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        let (engine_ref, old) = persisted_frozen_sidecar(&svc, &thread, None).await;
        assert!(
            frozen_reusable(&svc, &thread, &engine_ref).await,
            "baseline"
        );
        for ceiling in [MemoryAccessCeiling::None, MemoryAccessCeiling::Read] {
            svc.set_thread_ceiling(thread.clone(), ceiling)
                .await
                .unwrap();
        }
        assert!(
            !frozen_reusable(&svc, &thread, &engine_ref).await,
            "after A -> B -> A"
        );
        // The old session persists its block late (its write was queued before the change).
        persisted_frozen_sidecar(&svc, &thread, Some(old)).await;
        assert!(
            !frozen_reusable(&svc, &thread, &engine_ref).await,
            "late write"
        );
        drop(svc);
        let reopened = open_with_user_md(dir.path());
        reopened
            .set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        assert!(
            !frozen_reusable(&reopened, &thread, &engine_ref).await,
            "after a restart"
        );
    }

    /// P0-01.8: a memory-off change waits for a provider write that holds the send fence, holds
    /// new writes until it is done, and never waits forever on a write that does not finish.
    #[tokio::test(start_paused = true)]
    async fn the_send_fence_orders_writes_and_pauses_with_a_bound() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = Arc::new(
            MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
                .expect("open service"),
        );
        // No write in flight: the pause takes the fence at once.
        let pause = svc.send_fence_pause().await.expect("free fence");
        // A write that starts now waits for the change to be stored.
        let writer = tokio::spawn({
            let svc = Arc::clone(&svc);
            async move { svc.send_fence_read().await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!writer.is_finished(), "a write started during the pause");
        drop(pause);
        let held = writer.await.expect("writer");
        // A write that never finishes holds the pause only for the bound.
        let started = tokio::time::Instant::now();
        assert!(svc.send_fence_pause().await.is_none(), "the bound ran out");
        assert_eq!(started.elapsed(), SEND_FENCE_PAUSE_BOUND);
        drop(held);
        assert!(svc.send_fence_pause().await.is_some());
    }

    /// P0-01.8: a ceiling change waits for an admitted write that carries memory, moves the
    /// generation only after it, and is refused (nothing changed) when the write outlasts the bound.
    #[tokio::test(start_paused = true)]
    async fn a_ceiling_change_waits_for_admitted_writes_or_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = Arc::new(
            MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
                .expect("open service"),
        );
        let thread = ThreadId::new("ceiling-fence");
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await
            .unwrap();
        let g0 = svc.policy_generation_for(&thread);
        let admitted = svc.send_fence_read().await;
        let change = tokio::spawn({
            let svc = Arc::clone(&svc);
            let thread = thread.clone();
            async move {
                svc.set_thread_ceiling(thread, MemoryAccessCeiling::None)
                    .await
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!change.is_finished(), "changed under an admitted write");
        assert_eq!(svc.policy_generation_for(&thread), g0);
        drop(admitted);
        change
            .await
            .expect("task")
            .expect("changed after the write");
        let g1 = svc.policy_generation_for(&thread);
        assert_ne!(g1, g0);
        // An admitted write that outlasts the bound: the change is refused and nothing moves.
        let stuck = svc.send_fence_read().await;
        assert_eq!(
            svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
                .await,
            Err(PolicyChangeRefused::SendFenceBusy)
        );
        assert_eq!(svc.policy_generation_for(&thread), g1);
        assert_eq!(
            svc.thread_ceiling(&thread),
            LaunchMemoryCeiling::Explicit(MemoryAccessCeiling::None)
        );
        drop(stuck);
    }

    #[tokio::test]
    async fn mcp_handlers_and_context_capture_structured_turn_receipts_and_skip_refused_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");
        let caller = test_caller("thread-receipt-e2e", "run-alpha");

        for scope in [
            serde_json::json!({"kind":"thread", "thread":"other-thread"}),
            serde_json::json!({"kind":"thread", "thread":{"environmentId":"other-device", "threadId":"thread-receipt-e2e"}}),
        ] {
            let args =
                serde_json::from_value(serde_json::json!({"query":"test", "scope":scope})).unwrap();
            let SurfaceResult::Error { error } = mcp::handle_search(&svc, &caller, args).await
            else {
                panic!("foreign scope must be denied")
            };
            assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
        }
        let args = serde_json::from_value(serde_json::json!({"query":"test", "scope":{"kind":"thread", "thread":{"environmentId":"dev-test", "threadId":"thread-receipt-e2e"}}})).unwrap();
        assert!(matches!(
            mcp::handle_search(&svc, &caller, args).await,
            SurfaceResult::Ok { .. }
        ));

        // 1. Remember a durable fact -> Write receipt captured under caller.run_id.
        let rem = mcp::handle_remember(
            &svc,
            &caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Always prefer deterministic builds for release pipelines.".into(),
                memory_id: Some("pref-det".into()),
                project_key: None,
                source_id: Some("run-alpha".into()),
                provenance: Some("verified".into()),
                client_request_id: None,
            },
            None,
        )
        .await;
        assert!(matches!(rem, SurfaceResult::Ok { .. }));

        // 2. Context injection with receipt -> Provided receipt captured under same run_id.
        let block = session_memory_block_with_receipt(
            &svc,
            &caller.thread_id,
            Some(caller.run_id.as_str()),
            true,
            &ThreadKind::User,
            LaunchMemoryCeiling::KindDefault,
        )
        .await;
        assert!(block.is_some());

        // 3. Search + Read + Edit -> Recalled, Read, Write receipts captured.
        let search = mcp::handle_search(
            &svc,
            &caller,
            MemorySearchArgs {
                query: "deterministic builds".into(),
                scope: Some(MemoryScope::User),
                project_key: None,
                thread_id: None,
                limit: Some(5),
                scope_environment_id: None,
            },
        )
        .await;
        assert!(matches!(search, SurfaceResult::Ok { .. }));

        let read = mcp::handle_read(
            &svc,
            &caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false),
            },
        )
        .await;
        assert!(matches!(read, SurfaceResult::Ok { .. }));

        // 4. Secret-containing edit is refused and must NOT appear in receipts.
        let secret_edit = mcp::handle_edit(
            &svc,
            &caller,
            MemoryEditArgs {
                path: "concepts/secret-test.md".into(),
                content: "Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".into(),
                base_revision: None,
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
        )
        .await;
        assert!(matches!(secret_edit, SurfaceResult::Error { .. }));

        // 5. Forget -> Forgotten receipt captured.
        let forget = mcp::handle_forget(
            &svc,
            &caller,
            MemoryForgetArgs {
                memory_id: Some("pref-det".into()),
                sentence: None,
                source_id: None,
                path: None,
                client_request_id: None,
            },
        )
        .await;
        assert!(matches!(forget, SurfaceResult::Ok { .. }));

        let receipt = svc
            .turn_receipt(&caller.thread_id, "run-alpha")
            .expect("turn receipt keyed by caller.run_id");
        let kinds: Vec<TurnMemoryEntryKind> = receipt.entries.iter().map(|e| e.kind).collect();
        assert!(kinds.contains(&TurnMemoryEntryKind::Provided));
        assert!(kinds.contains(&TurnMemoryEntryKind::Recalled));
        assert!(kinds.contains(&TurnMemoryEntryKind::Read));
        assert!(kinds.contains(&TurnMemoryEntryKind::Write));
        assert!(kinds.contains(&TurnMemoryEntryKind::Forgotten));
        assert!(receipt.written_ids.iter().any(|id| id == "pref-det"));
        // Excerpts of forgotten memory_id must be scrubbed from earlier receipt entries.
        assert!(
            receipt
                .entries
                .iter()
                .filter(|e| e.memory_id.as_deref() == Some("pref-det"))
                .all(|e| e.excerpt.is_none()),
            "forgotten memory excerpt must be scrubbed from retained receipt"
        );
        assert!(
            !receipt
                .entries
                .iter()
                .any(|e| e.path.as_deref() == Some("concepts/secret-test.md"))
        );

        let envelope = to_turn_memory_envelope(&receipt);
        assert_eq!(envelope["turnMemory"]["turnId"], "run-alpha");
        assert!(
            !envelope["turnMemory"]["entries"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let wire_receipt = crate::memory::commands::turn_receipt(
            &svc,
            caller.thread_id.clone(),
            "run-alpha".to_owned(),
        )
        .await
        .expect("turn_receipt command");
        assert_eq!(wire_receipt.memory_turn_receipt, Some(Box::new(receipt)));
    }

    #[tokio::test]
    async fn service_facade_runs_dreaming_and_unified_bot_notes_end_to_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");

        // Dreaming consolidation via MemoryService facade.
        let threads = vec![DreamThreadInput {
            source_kind: Default::default(),
            thread_id: "thread-dream-facade".into(),
            project_key: Some("alpha".into()),
            scope: MemoryScope::Project,
            turns: vec![DreamTurn {
                seq: 1,
                turn_id: "t1".into(),
                role: DreamTurnRole::User,
                text: "We always use pnpm workspaces and keep rustfmt strict on project alpha."
                    .into(),
                timestamp: "2026-12-01T10:00:00Z".into(),
            }],
        }];
        let report = svc
            .run_dream_cycle(&threads, Utc::now())
            .await
            .expect("dream cycle");
        assert_eq!(report.status, MemoryDreamStatus::Completed);
        assert!(report.facts_verified >= 1);
        assert!(report.facts_written >= 1);
        assert_eq!(
            svc.last_dream_report().map(|r| r.run_id),
            Some(report.run_id)
        );

        // Unified bot notes write + CJK search + per-bot isolation via MemoryService facade.
        let bot_a = svc
            .write_bot_notes_unified(
                "bot-alpha".into(),
                "- 2026-12-01: 서울 리전 배포에서는 반드시 카나리 검증을 실행한다.\n".into(),
                None,
            )
            .await
            .expect("write bot alpha");
        assert_eq!(bot_a.notes.len(), 1);

        let _bot_b = svc
            .write_bot_notes_unified(
                "bot-beta".into(),
                "- 2026-12-01: 東京サーバーの監視アラートは専用チャンネルへ通知する。\n".into(),
                None,
            )
            .await
            .expect("write bot beta");

        let hits_a = svc
            .search_bot_notes("bot-alpha".into(), "서울 배포에서 카나리".into(), 5)
            .await
            .expect("search bot alpha");
        assert_eq!(hits_a.hits.len(), 1);
        assert_eq!(hits_a.hits[0].scope, "bot:bot-alpha");

        let cross = svc
            .search_bot_notes("bot-alpha".into(), "東京サーバー".into(), 5)
            .await
            .expect("cross-bot search");
        assert!(cross.hits.is_empty());

        let listed_a = svc
            .list_bot_notes_unified("bot-alpha".into())
            .await
            .expect("list bot alpha");
        assert_eq!(listed_a.revision, bot_a.revision);
    }

    #[tokio::test]
    async fn invariant_4_permanent_forget_purges_all_layers_blocks_revert_and_tracks_peer_acks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("open service");
        svc.register_trusted_peer("laptop-peer");

        // 1. Write an episodic Markdown shard and a UI edit creating `.history/runs.jsonl`.
        let shard_dir = svc.memory_root().join("episodic").join("2026-12-02");
        fs::create_dir_all(&shard_dir).unwrap();
        let secret_fact = "Always route secret canary builds through internal-codename-zephyr.";
        fs::write(
            shard_dir.join("home-mac.md"),
            format!(
                "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 10:00 UTC · thread:t1 · project:zephyr\n<!-- e:01JE9Z1A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-02 scope:shared -->\n- {secret_fact}\n"
            ),
        )
        .unwrap();

        let _ = svc
            .write_file(EditRequest {
                path: "projects/zephyr.md".to_owned(),
                content: format!("# Zephyr\n\n## Current\n- {secret_fact}\n"),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        let runs_before = svc.list_history_runs(Some(10), None).await.unwrap();
        assert_eq!(runs_before.len(), 1);
        let edit_run_id = runs_before[0].run_id.clone();

        // 2. Permanent forget scrubs live file, `.history/runs.jsonl`, AND Markdown episodic shard.
        let forget_res = svc
            .forget(ForgetRequest {
                sentence: Some("internal-codename-zephyr".to_owned()),
                actor: "ui".to_owned(),
                ..ForgetRequest::default()
            })
            .await
            .unwrap();
        assert!(!forget_res.noop);

        // The store drops a shard whose only entry was forgotten; a surviving shard must not
        // carry the sentence either.
        let shard_after = fs::read_to_string(shard_dir.join("home-mac.md")).unwrap_or_default();
        assert!(
            !shard_after.contains("internal-codename-zephyr"),
            "forgotten sentence must be purged from Markdown episodic shard"
        );

        let runs_after = svc.list_history_runs(Some(10), None).await.unwrap();
        assert!(
            runs_after.iter().all(|r| {
                !r.revertible
                    && r.files
                        .iter()
                        .all(|f| !f.unified_diff.contains("internal-codename-zephyr"))
            }),
            "forgotten sentence must be purged/scrubbed from .history/runs.jsonl diffs"
        );
        assert!(svc.revert_run(edit_run_id, None).await.is_err());

        // 3. Per-device tombstone purge ACK tracking: 1/2 before peer ACK, 2/2 after peer ACK.
        let progress_before = svc.tombstone_purge_progress();
        let entry = progress_before
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("tombstone tracked");
        assert_eq!(entry.total_devices, 2);
        assert_eq!(entry.acked_devices, vec!["home-mac".to_owned()]);
        assert_eq!(entry.pending_devices, vec!["laptop-peer".to_owned()]);

        let (_, local_vec, _, _) = svc.sync_hello_state().await.unwrap();
        let _ = svc
            .record_peer_ack(
                "laptop-peer".to_owned(),
                Some("node-laptop".to_owned()),
                Some("Laptop".to_owned()),
                local_vec,
            )
            .await
            .unwrap();

        let progress_after = svc.tombstone_purge_progress();
        let entry_after = progress_after
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("tombstone still tracked");
        assert_eq!(entry_after.total_devices, 2);
        assert_eq!(entry_after.acked_devices.len(), 2);
        assert!(entry_after.pending_devices.is_empty());
    }

    #[tokio::test]
    async fn remove_file_is_revertible_and_refuses_a_stale_base_revision() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");
        let written = svc
            .write_file(EditRequest {
                path: "projects/removal.md".to_owned(),
                content: "# Removal\n\n## Current\n- Keep the blue deploy lane.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        let stale = svc
            .remove_file(
                "projects/removal.md".to_owned(),
                Some("sha256:stale".to_owned()),
                "ui",
            )
            .await;
        assert!(
            matches!(stale, Err(MemoryError::Conflict { .. })),
            "{stale:?}"
        );
        assert!(svc.memory_root().join("projects/removal.md").exists());

        let run = svc
            .remove_file(
                "projects/removal.md".to_owned(),
                Some(written.revision),
                "ui",
            )
            .await
            .unwrap();
        assert_eq!(run.kind, MemoryHistoryRunKind::Remove);
        assert!(run.revertible);
        assert!(!svc.memory_root().join("projects/removal.md").exists());

        let revert = svc.revert_run(run.run_id.clone(), None).await.unwrap();
        assert_eq!(
            revert.restored_files,
            vec!["projects/removal.md".to_owned()]
        );
        let restored = svc
            .read_file("projects/removal.md".to_owned(), false)
            .await
            .unwrap();
        assert!(restored.content.contains("Keep the blue deploy lane."));
    }

    #[tokio::test]
    async fn three_way_reverse_merge_revert_preserves_later_manual_edits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");

        // Initial baseline.
        let base = svc
            .write_file(EditRequest {
                path: "concepts/build.md".to_owned(),
                content: "# Build\n- Keep kache enabled.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        // Run R1 adds an unwanted line.
        let r1 = svc
            .write_file(EditRequest {
                path: "concepts/build.md".to_owned(),
                content: "# Build\n- Keep kache enabled.\n- Unwanted experimental flag.\n"
                    .to_owned(),
                base_revision: Some(base.revision),
                require_base_if_exists: true,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();
        let runs = svc.list_history_runs(Some(10), None).await.unwrap();
        let r1_run_id = runs[0].run_id.clone();

        // Later manual edit adds another valuable line AFTER R1.
        let _ = svc
            .write_file(EditRequest {
                path: "concepts/build.md".to_owned(),
                content: "# Build\n- Keep kache enabled.\n- Unwanted experimental flag.\n- Manual rule added later.\n".to_owned(),
                base_revision: Some(r1.revision),
                require_base_if_exists: true,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        // 1-click revert of R1 removes ONLY the unwanted line while preserving the later manual edit!
        let rev = svc.revert_run(r1_run_id.clone(), None).await.unwrap();
        assert_eq!(rev.target_run_id, r1_run_id);
        assert_eq!(rev.restored_files, vec!["concepts/build.md".to_owned()]);
        assert_eq!(
            rev.merged_with_later_edits,
            vec!["concepts/build.md".to_owned()]
        );

        let final_doc = svc
            .read_file("concepts/build.md".to_owned(), false)
            .await
            .unwrap();
        assert!(final_doc.content.contains("Keep kache enabled."));
        assert!(!final_doc.content.contains("Unwanted experimental flag."));
        assert!(final_doc.content.contains("Manual rule added later."));

        let updated_runs = svc.list_history_runs(Some(10), None).await.unwrap();
        assert_eq!(updated_runs[0].kind, MemoryHistoryRunKind::Revert);
        let orig = updated_runs.iter().find(|r| r.run_id == r1_run_id).unwrap();
        assert_eq!(
            orig.reverted_by.as_deref(),
            Some(rev.revert_run_id.as_str())
        );
    }

    #[tokio::test]
    async fn effective_prompt_preview_enforces_independent_budgets_excludes_taxonomy_and_isolates_bots()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");

        let _ = svc
            .write_file(EditRequest {
                path: "USER.md".to_owned(),
                content: "- Prefers concise Rust diagnostics.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();
        let _ = svc
            .write_file(EditRequest {
                path: "MEMORY.md".to_owned(),
                content: format!("- {}\n", "R".repeat(3_000)),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();
        let _ = svc
            .write_file(EditRequest {
                path: "TAXONOMY.md".to_owned(),
                content: "SECRET_TAXONOMY_FILING_GUIDE_NEVER_INJECT\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();
        // Bot memory the frozen session L1 reads (`<memory>/bots/<botId>/MEMORY.md`); the preview
        // renders exactly that block.
        let _ = svc
            .write_file(EditRequest {
                path: "bots/ops-bot/MEMORY.md".to_owned(),
                content: "- Always verify Seoul canary before deploy.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        // Shared + bot preview: MEMORY.md truncates to 2,500 chars WITHOUT crowding out USER.md or bot memory,
        // and TAXONOMY.md is NEVER included (Invariant #2).
        let preview = svc
            .effective_prompt_preview(Some("ops-bot".to_owned()), false)
            .await
            .unwrap();
        assert!(
            preview
                .rendered
                .contains("Prefers concise Rust diagnostics.")
        );
        assert!(preview.rendered.contains("Seoul canary"));
        assert!(
            !preview
                .rendered
                .contains("SECRET_TAXONOMY_FILING_GUIDE_NEVER_INJECT")
        );
        let mem_slot = preview
            .slots
            .iter()
            .find(|s| s.slot == "global_rules")
            .unwrap();
        assert_eq!(
            mem_slot.chars_budget,
            goat2_contracts::limits::MEMORY_RULES_L1_MAX_CHARS as u32
        );
        assert!(mem_slot.chars_used <= goat2_contracts::limits::MEMORY_RULES_L1_MAX_CHARS as u32);
        assert!(mem_slot.truncated_chars > 0);

        // Bot with exclude_shared_memory = true excludes USER.md & MEMORY.md completely.
        let isolated = svc
            .effective_prompt_preview(Some("ops-bot".to_owned()), true)
            .await
            .unwrap();
        assert!(isolated.exclude_shared_memory);
        assert!(
            !isolated
                .rendered
                .contains("Prefers concise Rust diagnostics.")
        );
        assert!(!isolated.rendered.contains("RRRR"));
        assert!(isolated.rendered.contains("Seoul canary"));
    }

    #[tokio::test]
    async fn wire_commands_and_settings_v2_work_end_to_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");

        svc.update_settings_v2(
            true,
            false,
            MemoryEpisodicRetention::Days30,
            true,
            false,
            true,
        );
        assert_eq!(svc.episodic_retention(), MemoryEpisodicRetention::Days30);
        assert!(svc.is_dream_enabled());
        assert!(!svc.dream_require_l1_approval());
        assert!(svc.is_semantic_enabled());

        let dream_val = crate::memory::commands::dream_now(&svc, Some(true))
            .await
            .expect("dream_now");
        assert!(dream_val.memory_dream.is_some());

        let cancel_val = crate::memory::commands::cancel_dream(&svc)
            .await
            .expect("cancel_dream");
        assert_eq!(cancel_val.memory_dream_cancelled, Some(false));

        let sem_val = crate::memory::commands::semantic_action(&svc, "rebuild".to_owned())
            .await
            .expect("semantic rebuild");
        assert!(sem_val.memory_semantic.is_some());

        let hist_val = crate::memory::commands::list_history_runs(&svc, Some(10), None)
            .await
            .expect("list_history_runs");
        assert!(hist_val.memory_history_runs.is_some());

        let prompt_val = crate::memory::commands::effective_prompt(&svc, None, false)
            .await
            .expect("effective_prompt");
        assert!(prompt_val.memory_effective_prompt.is_some());

        let pending = crate::memory::commands::dream_pending(&svc)
            .await
            .expect("dream_pending");
        assert!(pending.memory_dream_pending.is_none());
        let resolved = crate::memory::commands::resolve_dream(&svc, true, None)
            .await
            .expect("resolve without pending");
        assert_eq!(resolved.memory_dream_resolved, Some(false));
        let missing = crate::memory::commands::turn_receipt(
            &svc,
            ThreadId::new("thread-missing"),
            "run-missing".to_owned(),
        )
        .await
        .expect("missing turn receipt");
        assert!(missing.memory_turn_receipt.is_none());
    }

    struct GatedMockByteSource {
        files: HashMap<String, Vec<u8>>,
        open_calls: std::sync::atomic::AtomicUsize,
        gate: watch::Receiver<bool>,
        entered_tx: watch::Sender<usize>,
    }

    impl GatedMockByteSource {
        fn new(
            files: HashMap<String, Vec<u8>>,
            gate: watch::Receiver<bool>,
        ) -> (Arc<Self>, watch::Receiver<usize>) {
            let (entered_tx, entered_rx) = watch::channel(0usize);
            (
                Arc::new(Self {
                    files,
                    open_calls: std::sync::atomic::AtomicUsize::new(0),
                    gate,
                    entered_tx,
                }),
                entered_rx,
            )
        }

        fn calls(&self) -> usize {
            self.open_calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl super::super::model_manager::BekkoByteSource for GatedMockByteSource {
        async fn open(
            &self,
            url: &str,
            range_start: u64,
        ) -> Result<
            super::super::model_manager::BekkoByteStream,
            super::super::model_manager::BekkoDownloadError,
        > {
            let count = self.open_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.entered_tx.send(count);
            let mut gate_rx = self.gate.clone();
            let _ = gate_rx.wait_for(|released| *released).await;
            let Some(bytes) = self.files.get(url) else {
                return Err(
                    super::super::model_manager::BekkoDownloadError::HttpStatus {
                        status: 404,
                        url: url.to_owned(),
                    },
                );
            };
            let start = (range_start as usize).min(bytes.len());
            Ok(super::super::model_manager::BekkoByteStream {
                start_offset: start as u64,
                total_bytes: Some(bytes.len() as u64),
                reader: Box::pin(std::io::Cursor::new(bytes[start..].to_vec())),
            })
        }
    }

    #[derive(Default)]
    struct FakeSemanticBackend {
        loaded: AtomicBool,
        embedder: goat2_memory::semantic::DeterministicHashEmbedder,
    }

    impl goat2_memory::semantic::BekkoInferenceBackend for FakeSemanticBackend {
        fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
            self.loaded.store(true, Ordering::SeqCst);
            Ok(super::super::model_manager::BEKKO_ESTIMATED_RAM_BYTES)
        }

        fn unload(&self) {
            self.loaded.store(false, Ordering::SeqCst);
        }

        fn is_loaded(&self) -> bool {
            self.loaded.load(Ordering::SeqCst)
        }

        fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
            use goat2_memory::semantic::Embedder as _;
            self.embedder.embed(texts)
        }
    }

    fn build_mock_bekko_fixture() -> (
        super::super::model_manager::BekkoModelManifest,
        HashMap<String, Vec<u8>>,
    ) {
        use super::super::model_manager::{
            BEKKO_DEFAULT_REVISION, BEKKO_LICENSE, BEKKO_MODEL_ID, BekkoArtifactSpec,
            BekkoModelManifest, sha256_hex,
        };
        let model_bytes = vec![0x5Au8; 24 * 1024];
        let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
        let manifest = BekkoModelManifest {
            model_id: BEKKO_MODEL_ID.to_owned(),
            revision: BEKKO_DEFAULT_REVISION.to_owned(),
            license: BEKKO_LICENSE.to_owned(),
            artifacts: vec![
                BekkoArtifactSpec {
                    filename: "model_quantized.onnx".to_owned(),
                    url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
                    sha256: sha256_hex(&model_bytes),
                    size_bytes: model_bytes.len() as u64,
                },
                BekkoArtifactSpec {
                    filename: "tokenizer.json".to_owned(),
                    url: "https://example.test/bekko/tokenizer.json".to_owned(),
                    sha256: sha256_hex(&tok_bytes),
                    size_bytes: tok_bytes.len() as u64,
                },
            ],
        };
        let mut files = HashMap::new();
        files.insert(manifest.artifacts[0].url.clone(), model_bytes);
        files.insert(manifest.artifacts[1].url.clone(), tok_bytes);
        (manifest, files)
    }

    #[tokio::test]
    async fn ws_download_is_non_blocking_streams_progress_prewarms_indexes_vectors_and_is_idempotent()
     {
        use goat2_contracts::MemorySemanticState;
        use goat2_memory::paths::INDEX_DIR;
        use goat2_memory::semantic::{VECTOR_INDEX_BIN_FILE, VECTOR_INDEX_META_FILE};

        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (gate_tx, gate_rx) = watch::channel(false);
        let (source, mut entered_rx) = GatedMockByteSource::new(files, gate_rx);

        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source.clone(),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        mgr.set_inference_backend(Arc::new(FakeSemanticBackend::default()));

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            mgr,
        )
        .expect("open service");

        svc.write_file(EditRequest {
            path: "projects/bekko.md".to_owned(),
            content: "# Bekko\n\n## Current\n- Folder-first Markdown memory with local semantic vectors.\n"
                .to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write memory file");

        let mut status_rx = svc.watch_status();
        let mut sem_rx = svc.model_manager().watch_status();
        svc.start_background();

        // Explicit WS `"download"` must return immediately with `Downloading` while gate is closed.
        let first = tokio::time::timeout(
            Duration::from_secs(1),
            svc.handle_semantic_action("download"),
        )
        .await
        .expect("WS download must not block")
        .expect("download action");
        assert_eq!(first.state, MemorySemanticState::Downloading);
        assert_eq!(first.download_percent, Some(0));

        // Wait until the background task actually enters the gated byte source.
        tokio::time::timeout(Duration::from_secs(5), entered_rx.wait_for(|&n| n >= 1))
            .await
            .expect("background download started")
            .expect("entered channel open");

        // Concurrent `"download"` call must be idempotent and return immediately without spawning a second fetch.
        let second = tokio::time::timeout(
            Duration::from_secs(1),
            svc.handle_semantic_action("download"),
        )
        .await
        .expect("second WS download must not block")
        .expect("second download action");
        assert_eq!(second.state, MemorySemanticState::Downloading);
        assert_eq!(source.calls(), 1);

        // Release the gate: background download completes, auto-prewarms, and builds vector index.
        let _ = gate_tx.send(true);

        let final_sem = tokio::time::timeout(
            Duration::from_secs(5),
            sem_rx
                .wait_for(|st| st.state == MemorySemanticState::ReadyWarm && st.indexed_chunks > 0),
        )
        .await
        .expect("model reaches ReadyWarm with indexed vectors")
        .expect("semantic watch channel open")
        .clone();
        assert_eq!(final_sem.download_percent, Some(100));
        assert!(final_sem.ram_bytes > 0);
        assert_eq!(source.calls(), 2, "must fetch each artifact exactly once");

        // Debounced HostFrame::MemoryStatus feed must also receive the ReadyWarm + indexed_chunks update.
        let live_snap = tokio::time::timeout(
            Duration::from_secs(5),
            status_rx.wait_for(|snap| {
                snap.semantic.state == MemorySemanticState::ReadyWarm
                    && snap.semantic.indexed_chunks > 0
            }),
        )
        .await
        .expect("status feed receives live semantic update")
        .expect("status channel open")
        .clone();
        assert_eq!(live_snap.semantic.ram_bytes, final_sem.ram_bytes);
        assert!(live_snap.dream_enabled);

        assert!(
            svc.memory_root()
                .join(INDEX_DIR)
                .join(VECTOR_INDEX_BIN_FILE)
                .is_file()
        );
        assert!(
            svc.memory_root()
                .join(INDEX_DIR)
                .join(VECTOR_INDEX_META_FILE)
                .is_file()
        );
        svc.shutdown();
    }

    #[tokio::test]
    async fn startup_auto_download_respects_guard_runs_non_blockingly_and_cancels_on_shutdown() {
        use goat2_contracts::MemorySemanticState;

        // 1. Default in tests: auto-download on startup is OFF.
        let dir_off = tempfile::tempdir().expect("tempdir");
        let (manifest_off, files_off) = build_mock_bekko_fixture();
        let (_gate_off_tx, gate_off_rx) = watch::channel(false);
        let (source_off, _entered_off_rx) = GatedMockByteSource::new(files_off, gate_off_rx);
        let mgr_off = BekkoModelManager::with_manifest_and_source(
            dir_off.path().to_path_buf(),
            true,
            manifest_off,
            source_off.clone(),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        let svc_off = MemoryService::open_with_model_manager(
            dir_off.path().to_path_buf(),
            "home-mac",
            true,
            false,
            mgr_off,
        )
        .expect("open service off");
        svc_off.start_background();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(source_off.calls(), 0);
        assert_eq!(
            svc_off.semantic_status().state,
            MemorySemanticState::NotDownloaded
        );
        svc_off.shutdown();

        // 2. Enabled explicitly: `start_background` kicks off non-blocking download and `shutdown` cancels cleanly.
        let dir_on = tempfile::tempdir().expect("tempdir");
        let (manifest_on, files_on) = build_mock_bekko_fixture();
        let (_gate_on_tx, gate_on_rx) = watch::channel(false);
        let (source_on, mut entered_on_rx) = GatedMockByteSource::new(files_on, gate_on_rx);
        let mgr_on = BekkoModelManager::with_manifest_and_source(
            dir_on.path().to_path_buf(),
            true,
            manifest_on,
            source_on,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        let svc_on = MemoryService::open_with_model_manager(
            dir_on.path().to_path_buf(),
            "home-mac",
            true,
            false,
            mgr_on,
        )
        .expect("open service on");
        svc_on.set_auto_download_on_startup(true);
        svc_on.start_background();

        tokio::time::timeout(Duration::from_secs(5), entered_on_rx.wait_for(|&n| n >= 1))
            .await
            .expect("startup auto-download entered source")
            .expect("entered channel open");
        assert_eq!(
            svc_on.semantic_status().state,
            MemorySemanticState::Downloading
        );

        svc_on.shutdown();

        // Wait until the RAII drop guard clears `download_in_flight`.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while svc_on.download_in_flight.load(Ordering::SeqCst) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for cancelled startup download to stop"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_ne!(
            svc_on.semantic_status().state,
            MemorySemanticState::Downloading
        );
        assert!(!svc_on.model_manager().is_installed_on_disk());
    }

    #[tokio::test]
    async fn hybrid_rebuild_rebuilds_fts_and_vectors_and_ui_command_search_uses_v2_hybrid() {
        use goat2_contracts::{MemoryMatchKind, MemorySemanticState};
        use goat2_memory::paths::INDEX_DIR;
        use goat2_memory::semantic::{VECTOR_INDEX_BIN_FILE, VECTOR_INDEX_META_FILE};

        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (_gate_tx, gate_rx) = watch::channel(true);
        let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);

        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        mgr.download().await.expect("pre-install mock artifacts");
        mgr.set_inference_backend(Arc::new(FakeSemanticBackend::default()));
        // Intentionally leave unloaded (`ReadyUnloaded`) to verify rebuild auto-prewarms first.
        assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            mgr,
        )
        .expect("open service");

        svc.write_file(EditRequest {
            path: "projects/bekko.md".to_owned(),
            content: "# Bekko\n\n## Current\n- 병준은 마크다운 기반 로컬 메모리와 시맨틱 검색을 사용한다.\n"
                .to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write project memory");

        let bin_path = svc
            .memory_root()
            .join(INDEX_DIR)
            .join(VECTOR_INDEX_BIN_FILE);
        let meta_path = svc
            .memory_root()
            .join(INDEX_DIR)
            .join(VECTOR_INDEX_META_FILE);
        assert!(!bin_path.exists());

        // WS `memory_semantic_action("rebuild")` must auto-prewarm and rebuild BOTH FTS + vectors.
        let sem_cmd = crate::memory::commands::semantic_action(&svc, "rebuild".to_owned())
            .await
            .expect("semantic rebuild command");
        let sem_status = sem_cmd.memory_semantic.expect("semantic status");
        assert_eq!(sem_status.state, MemorySemanticState::ReadyWarm);
        assert!(sem_status.indexed_chunks > 0);
        assert_eq!(sem_status.stale_files, 0);
        let build = sem_status
            .vector_build
            .as_ref()
            .expect("vector build status");
        assert_eq!(build.reason, "missing_or_invalid_index");
        assert_eq!(build.outcome, "committed");
        assert_eq!(build.provider, "unknown");
        assert!(build.items > 0);
        assert_eq!(build.chunks, sem_status.indexed_chunks);
        assert!(build.duration_ms.is_some());
        assert!(build.error.is_none());
        assert!(bin_path.is_file());
        assert!(meta_path.is_file());
        let built_at = sem_status
            .last_built_at
            .as_ref()
            .expect("last successful build time");
        assert!(chrono::DateTime::parse_from_rfc3339(built_at).is_ok());

        // UI `commands::search` must route through Memory v2 hybrid search (FTS + Bekko vectors).
        let search_cmd = crate::memory::commands::search(
            &svc,
            "병준 로컬 메모리 시맨틱 검색".to_owned(),
            None,
            None,
            None,
            Some(5),
        )
        .await
        .expect("ui commands::search");
        let search_res = search_cmd.memory_search.expect("memory_search payload");
        assert!(
            !search_res.hits.is_empty(),
            "expected Memory v2 hybrid search hit for Korean semantic query"
        );
        assert_eq!(search_res.hits[0].path, "projects/bekko.md");
        assert!(matches!(
            search_res.hits[0].match_kind,
            MemoryMatchKind::Hybrid | MemoryMatchKind::Semantic | MemoryMatchKind::Fts
        ));

        let snap = svc.refresh_status_now().await.expect("refresh status");
        assert_eq!(snap.semantic.state, MemorySemanticState::ReadyWarm);
        assert_eq!(snap.semantic.indexed_chunks, sem_status.indexed_chunks);
        assert_eq!(snap.semantic.last_built_at.as_ref(), Some(built_at));
    }

    #[tokio::test]
    async fn memory_service_open_attaches_default_onnx_backend_when_available() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");
        let default_available = goat2_memory::semantic::default_onnx_backend().is_some();
        assert_eq!(
            svc.model_manager().has_inference_backend(),
            default_available
        );
        assert!(
            default_available,
            "expected goat2_memory::semantic::default_onnx_backend() to be Some when semantic-onnx is active"
        );
    }

    #[tokio::test]
    async fn idle_unload_followed_by_session_start_auto_reprewarms_to_ready_warm() {
        use goat2_contracts::MemorySemanticState;

        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (_gate_tx, gate_rx) = watch::channel(true);
        let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
        let mm = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source,
            Duration::from_secs(600),
        );
        mm.set_inference_backend(Arc::new(FakeSemanticBackend::default()));
        mm.download().await.expect("install test model");

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            Arc::clone(&mm),
        )
        .expect("open service");

        // Prewarm -> ReadyWarm, then simulate an idle unload -> ReadyUnloaded.
        let warm = svc
            .handle_semantic_action("prewarm")
            .await
            .expect("prewarm");
        assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
        let unloaded = svc.handle_semantic_action("unload").await.expect("unload");
        assert_eq!(unloaded.state, MemorySemanticState::ReadyUnloaded);
        assert!(!svc.model_manager().is_vector_ready());

        // Starting a new session must automatically re-prewarm in the background back to ReadyWarm!
        let mut sem_rx = svc.model_manager().watch_status();
        svc.on_session_started();
        assert_eq!(svc.model_manager().active_sessions(), 1);
        let rewarmed = tokio::time::timeout(
            Duration::from_secs(5),
            sem_rx.wait_for(|st| st.state == MemorySemanticState::ReadyWarm),
        )
        .await
        .expect("on_session_started must re-prewarm unloaded Bekko model to ReadyWarm")
        .expect("status channel open")
        .clone();
        assert_eq!(rewarmed.state, MemorySemanticState::ReadyWarm);
        assert!(svc.model_manager().is_vector_ready());
        svc.on_session_ended();
        assert_eq!(svc.model_manager().active_sessions(), 0);
    }

    #[tokio::test]
    async fn ui_commands_search_handles_short_queries_and_deduplicates_per_file_and_tracks_stale() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");

        let _ = svc
            .write_file(EditRequest {
                path: "concepts/tooling.md".to_owned(),
                content: "# Tooling\n\n## Current\n- CI pipeline runs Go checks.\n\n## More\n- CI pipeline caches Go modules and rust crates.\n"
                    .to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .expect("write tooling");

        // Writing without a warm embedder marks files stale; rebuild without embedder must NOT
        // silently zero out stale_files!
        assert!(svc.semantic_status().stale_files >= 1);
        let sem_after = svc
            .handle_semantic_action("rebuild")
            .await
            .expect("fts rebuild");
        assert!(
            sem_after.stale_files >= 1,
            "rebuild without a warm vector embedder must preserve stale_files"
        );

        // Short 2-char ASCII queries ("CI", "Go") must still match via UI commands::search.
        let ci_res =
            crate::memory::commands::search(&svc, "CI".to_owned(), None, None, None, Some(5))
                .await
                .expect("short query CI")
                .memory_search
                .expect("search payload");
        assert!(
            ci_res.hits.iter().any(|h| h.path == "concepts/tooling.md"),
            "expected short query 'CI' to match concepts/tooling.md: {ci_res:?}"
        );

        // Multi-chunk matches in one file must deduplicate to one best hit per file path.
        let multi_res = crate::memory::commands::search(
            &svc,
            "pipeline".to_owned(),
            None,
            None,
            None,
            Some(10),
        )
        .await
        .expect("multi chunk query")
        .memory_search
        .expect("search payload");
        let matching_paths: Vec<&str> = multi_res
            .hits
            .iter()
            .filter(|h| h.path == "concepts/tooling.md")
            .map(|h| h.path.as_str())
            .collect();
        assert_eq!(
            matching_paths.len(),
            1,
            "UI commands::search must deduplicate multiple chunk hits per file: {multi_res:?}"
        );
    }

    #[tokio::test]
    async fn vector_rebuild_respects_shutdown_cancel_flag() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (_gate_tx, gate_rx) = watch::channel(true);
        let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
        let mm = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source,
            Duration::from_secs(600),
        );
        mm.set_inference_backend(Arc::new(FakeSemanticBackend::default()));
        mm.download().await.expect("install model");
        mm.prewarm();

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            Arc::clone(&mm),
        )
        .expect("open service");
        let _ = svc
            .write_file(EditRequest {
                path: "concepts/cancel.md".to_owned(),
                content: "## Current\n- Cancellation test entry.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .expect("write");

        let cancel = AtomicBool::new(true);
        let outcome = rebuild_vectors_unlocked(&svc.store, &svc.model_manager, &cancel, false);
        assert_eq!(outcome.unwrap(), VectorRebuildOutcome::Skipped);
        // Also verify VectorIndex::build_in_memory_batched stops cleanly when cancel is armed.
        let chunks = svc
            .run_blocking(|s| s.collect_vector_chunks())
            .await
            .expect("chunks");
        let built = goat2_memory::semantic::VectorIndex::build_in_memory_batched(
            svc.memory_root(),
            "test-model",
            "test-sha",
            goat2_memory::semantic::BEKKO_EMBEDDING_DIM,
            &chunks,
            Some(&cancel),
            |texts| {
                svc.model_manager()
                    .with_ready_embedder(|emb| emb.expect("warm embedder").embed(texts))
            },
        );
        assert!(matches!(built, Err(MemoryError::IndexUnavailable(_))));
    }

    #[tokio::test]
    async fn permanent_forget_mid_unlocked_rebuild_never_resurrects_vectors_on_disk_or_in_memory() {
        use goat2_memory::paths::INDEX_DIR;
        use goat2_memory::semantic::VECTOR_INDEX_META_FILE;

        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (_gate_tx, gate_rx) = watch::channel(true);
        let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
        let mm = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source,
            Duration::from_secs(600),
        );
        mm.set_inference_backend(Arc::new(FakeSemanticBackend::default()));
        mm.download().await.expect("install model");
        mm.prewarm();

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            Arc::clone(&mm),
        )
        .expect("open service");

        svc.write_file(EditRequest {
            path: "projects/secret-terrace.md".to_owned(),
            content: "# Secret\n\n## Secret Bamboo Terrace\n- Confidential location note.\n"
                .to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write secret page");
        svc.write_file(EditRequest {
            path: "projects/public-keep.md".to_owned(),
            content: "# Keep\n\n## Public Keep\n- Regular engineering decision.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write keep page");

        // Initial clean rebuild so `.index/bekko-vectors.*` exists on disk.
        svc.handle_semantic_action("rebuild")
            .await
            .expect("initial rebuild");

        // 1. Snapshot chunks & mutation_epoch before a concurrent Permanent Forget.
        let (snapshot_epoch, pre_forget_chunks) = svc
            .run_blocking(|s| Ok((s.mutation_epoch(), s.collect_vector_chunks()?)))
            .await
            .expect("snapshot");
        assert!(
            pre_forget_chunks
                .iter()
                .any(|c| c.path == "projects/secret-terrace.md")
        );

        // 2. Permanent Forget lands while unlocked embedding is in flight.
        let forget_res = svc
            .forget(ForgetRequest {
                path: Some("projects/secret-terrace.md".to_owned()),
                actor: "ui".to_owned(),
                ..ForgetRequest::default()
            })
            .await
            .expect("permanent forget");
        assert!(!forget_res.noop);

        // 3. Stale in-memory build completes from pre-forget chunks — MUST NOT touch disk yet!
        let (model_id, model_sha, dim) = svc.model_manager().with_ready_embedder(|emb| {
            let e = emb.expect("warm embedder");
            (
                e.model_id().to_owned(),
                e.model_sha256().to_owned(),
                e.dimension(),
            )
        });
        let stale_built = goat2_memory::semantic::VectorIndex::build_in_memory_batched(
            svc.memory_root(),
            &model_id,
            &model_sha,
            dim,
            &pre_forget_chunks,
            None,
            |texts| {
                svc.model_manager()
                    .with_ready_embedder(|emb| emb.expect("warm embedder").embed(texts))
            },
        )
        .expect("build stale in-memory index");

        // 4. Commit under store lock MUST detect epoch mismatch and discard stale build!
        let committed = svc
            .run_blocking(move |s| s.commit_rebuilt_vector_index(snapshot_epoch, stale_built))
            .await
            .expect("commit check");
        assert_eq!(
            committed, None,
            "stale pre-forget vector build must be rejected by mutation_epoch"
        );

        // 5. Verify NEITHER in-memory index NOR on-disk `.index/bekko-vectors.meta.json` contains
        //    any trace of the forgotten page!
        let in_memory_has_forgotten = svc
            .run_blocking(|s| {
                Ok(s.vector_index().meta().is_some_and(|m| {
                    m.entries.iter().any(|e| {
                        e.path == "projects/secret-terrace.md" || e.section_title.contains("Bamboo")
                    })
                }))
            })
            .await
            .expect("inspect memory index");
        assert!(
            !in_memory_has_forgotten,
            "in-memory vector index must never resurrect forgotten content"
        );

        let meta_json = fs::read_to_string(
            svc.memory_root()
                .join(INDEX_DIR)
                .join(VECTOR_INDEX_META_FILE),
        )
        .expect("read meta json");
        assert!(
            !meta_json.contains("secret-terrace") && !meta_json.contains("Bamboo"),
            "on-disk bekko-vectors.meta.json must never resurrect forgotten content: {meta_json}"
        );
    }

    #[tokio::test]
    async fn failed_prewarm_error_state_is_not_retried_on_session_start_or_search() {
        use goat2_contracts::MemorySemanticState;
        use std::sync::atomic::AtomicUsize;

        struct CountingFailBackend {
            loads: Arc<AtomicUsize>,
        }

        impl goat2_memory::semantic::BekkoInferenceBackend for CountingFailBackend {
            fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
                self.loads.fetch_add(1, Ordering::SeqCst);
                Err(MemoryError::IndexUnavailable(
                    "simulated corrupt onnx".to_owned(),
                ))
            }
            fn unload(&self) {}
            fn is_loaded(&self) -> bool {
                false
            }
            fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
                Err(MemoryError::IndexUnavailable("not loaded".to_owned()))
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let (manifest, files) = build_mock_bekko_fixture();
        let (_gate_tx, gate_rx) = watch::channel(true);
        let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
        let loads = Arc::new(AtomicUsize::new(0));
        let mm = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            source,
            Duration::from_secs(600),
        );
        mm.set_inference_backend(Arc::new(CountingFailBackend {
            loads: Arc::clone(&loads),
        }));
        mm.download().await.expect("install model");

        let svc = MemoryService::open_with_model_manager(
            dir.path().to_path_buf(),
            "home-mac",
            true,
            false,
            Arc::clone(&mm),
        )
        .expect("open service");

        // First explicit prewarm fails -> transitions to Error (1 load attempt).
        let failed = svc
            .handle_semantic_action("prewarm")
            .await
            .expect("prewarm result");
        assert_eq!(failed.state, MemorySemanticState::Error);
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        // Subsequent session starts and searches must NOT retry loading in Error state!
        svc.on_session_started();
        let _ = svc
            .search_hybrid(goat2_memory::search::HybridSearchV2Request {
                query: "hello world".to_owned(),
                ..Default::default()
            })
            .await
            .expect("search fallback");
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(
            loads.load(Ordering::SeqCst),
            1,
            "Error state must not retry ONNX load on every session start or search"
        );
        svc.on_session_ended();
    }

    #[tokio::test]
    async fn refresh_status_now_populates_all_v2_runtime_fields_and_stage_subscriber_broadcasts_live_transitions()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");

        // Initial snapshot from open() already has live v2 fields populated.
        let initial = svc.watch_status().borrow().clone();
        assert_eq!(
            initial.memory_root_path,
            svc.memory_root().display().to_string()
        );
        assert!(initial.semantic.enabled);
        assert_eq!(initial.episodic_retention, MemoryEpisodicRetention::Days90);
        assert!(initial.dream_enabled);
        assert!(initial.dream_require_l1_approval);
        assert_eq!(initial.dream_leader_device.as_deref(), Some("home-mac"));
        assert_eq!(initial.dream_pending_sessions, 0);
        assert!(initial.dream_stage.is_none());
        assert!(!initial.has_git_dir);
        assert!(initial.pending_l1_approval.is_none());

        // Mutate live v2 settings, create .git dir, record pending sessions, and mark files stale.
        svc.update_settings_v2(
            true,
            false,
            MemoryEpisodicRetention::Days30,
            false,
            false,
            false,
        );
        fs::create_dir_all(svc.memory_root().join(".git")).expect("mkdir .git");
        svc.dream_engine()
            .cursor_store()
            .record_completed_session()
            .unwrap();
        svc.dream_engine()
            .cursor_store()
            .record_completed_session()
            .unwrap();
        svc.model_manager().update_index_counts(0, 2);

        let refreshed = svc.refresh_status_now().await.expect("refresh_status_now");
        assert_eq!(
            refreshed.memory_root_path,
            svc.memory_root().display().to_string()
        );
        assert!(!refreshed.semantic.enabled);
        assert_eq!(refreshed.semantic.indexed_chunks, 0);
        assert_eq!(refreshed.semantic.stale_files, 2);
        assert_eq!(
            refreshed.episodic_retention,
            MemoryEpisodicRetention::Days30
        );
        assert!(!refreshed.dream_enabled);
        assert!(!refreshed.dream_require_l1_approval);
        assert_eq!(refreshed.dream_leader_device.as_deref(), Some("home-mac"));
        assert_eq!(refreshed.dream_pending_sessions, 2);
        assert!(refreshed.has_git_dir);

        // Verify JSON serialization preserves explicit `false` booleans on the wire.
        let wire = serde_json::to_value(&refreshed).expect("serialize status");
        assert_eq!(wire["dreamEnabled"], serde_json::json!(false));
        assert_eq!(wire["dreamRequireL1Approval"], serde_json::json!(false));
        assert_eq!(wire["semantic"]["enabled"], serde_json::json!(false));
        assert_eq!(wire["hasGitDir"], serde_json::json!(true));

        // Start background tasks and verify stage_tx has an active subscriber that broadcasts live
        // dream_stage transitions on watch_status().
        svc.start_background();
        let mut status_rx = svc.watch_status();
        let _ = status_rx.borrow_and_update();

        let (seen_stage_tx, seen_stage_rx) = tokio::sync::oneshot::channel::<Option<String>>();
        let collector = tokio::spawn(async move {
            let mut seen = None;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline {
                if tokio::time::timeout(Duration::from_millis(500), status_rx.changed())
                    .await
                    .is_ok_and(|r| r.is_ok())
                {
                    let st = status_rx.borrow_and_update().dream_stage.clone();
                    if st.is_some() {
                        seen = st;
                        break;
                    }
                }
            }
            let _ = seen_stage_tx.send(seen);
        });

        // Use a custom leader oracle that briefly yields in Stage 4 so the stage transition task
        // reliably observes a non-None stage.
        struct YieldingLeaderOracle;
        #[async_trait::async_trait]
        impl crate::memory::dream::DreamLeaderOracle for YieldingLeaderOracle {
            async fn leader_status(&self) -> crate::memory::dream::DreamLeaderStatus {
                tokio::time::sleep(Duration::from_millis(25)).await;
                crate::memory::dream::DreamLeaderStatus {
                    is_leader: true,
                    leader_device: Some("home-mac".to_owned()),
                    raft_term: None,
                    reason: "test_leader".to_owned(),
                }
            }
        }
        svc.dream_engine()
            .set_leader_oracle(Arc::new(YieldingLeaderOracle));

        let dream_res = svc
            .run_transactional_dream_now(TransactionalDreamOptions {
                force: true,
                dry_run: false,
                require_l1_approval: true,
                episodic_retention: MemoryEpisodicRetention::Never,
                ..TransactionalDreamOptions::default()
            })
            .await
            .expect("run dream");
        assert_eq!(dream_res.report.status, MemoryDreamStatus::Completed);

        let seen_stage = seen_stage_rx.await.expect("collector result");
        collector.await.expect("collector join");
        assert!(
            seen_stage.is_some(),
            "expected watch_status() to observe a live dream_stage transition"
        );

        let after_dream = svc.refresh_status_now().await.expect("refresh after dream");
        assert!(after_dream.dream_stage.is_none());
        assert!(after_dream.dream_last_run_at.is_some());
        assert_eq!(after_dream.dream_pending_sessions, 0);
    }

    #[tokio::test]
    async fn pending_l1_approval_lifecycle_surfaces_in_status_survives_restart_and_supports_approve_and_reject()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("open service");
        assert!(svc.dream_require_l1_approval());

        // Seed an episodic shard with a src:user operating rule so default-ON require_l1_approval
        // stages a PendingL1Approval proposal rather than overwriting MEMORY.md directly.
        let shard_dir = svc.memory_root().join("episodic").join("2026-12-02");
        fs::create_dir_all(&shard_dir).unwrap();
        fs::write(
            shard_dir.join("home-mac.md"),
            "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 10:00 UTC · thread:t1 · project:goat2\n<!-- e:01JE9Z2A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-02 scope:shared -->\n- Always run cargo clippy with -D warnings before pushing.\n",
        )
        .unwrap();

        let dream_cmd = crate::memory::commands::dream_now(&svc, Some(false))
            .await
            .expect("dream_now");
        assert_eq!(
            dream_cmd.memory_dream.as_ref().map(|r| r.status),
            Some(MemoryDreamStatus::Completed)
        );
        // MEMORY.md must NOT be written yet while awaiting approval.
        assert!(svc.read_file("MEMORY.md".to_owned(), false).await.is_err());

        let pending = svc
            .pending_l1_approval()
            .expect("read pending")
            .expect("pending proposal staged");
        assert!(
            pending
                .proposed_content
                .contains("Always run cargo clippy with -D warnings before pushing.")
        );
        assert!(pending.unified_diff.contains("MEMORY.md"));

        let snap = svc.refresh_status_now().await.expect("refresh status");
        assert_eq!(snap.pending_l1_approval.as_ref(), Some(&pending));

        // Simulate restart: reopening MemoryService on the same data_dir recovers the pending L1
        // approval right into the initial status snapshot.
        let svc_restarted = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
            .expect("reopen service");
        assert_eq!(
            svc_restarted
                .watch_status()
                .borrow()
                .pending_l1_approval
                .as_ref(),
            Some(&pending)
        );

        // Mismatched run_id is refused with Conflict.
        let wrong_approve = crate::memory::commands::approve_pending_l1(
            &svc_restarted,
            Some("dream-wrong-id".to_owned()),
        )
        .await;
        assert!(wrong_approve.is_err());

        // Rejecting via RPC command discards the pending proposal without modifying MEMORY.md.
        let reject_val = crate::memory::commands::reject_pending_l1(
            &svc_restarted,
            Some(pending.run_id.clone()),
        )
        .await
        .expect("reject_pending_l1");
        let reject_res = reject_val.memory_pending_l1.expect("reject result");
        assert!(!reject_res.approved);
        assert!(reject_res.applied);
        assert_eq!(reject_res.run_id.as_deref(), Some(pending.run_id.as_str()));
        assert!(
            svc_restarted
                .read_file("MEMORY.md".to_owned(), false)
                .await
                .is_err()
        );
        assert!(
            svc_restarted
                .watch_status()
                .borrow()
                .pending_l1_approval
                .is_none()
        );

        // Stage a second proposal and approve it via RPC command -> commits MEMORY.md, records
        // Dreaming history run, clears pending status, and emits LocalWrite sync trigger.
        fs::write(
            shard_dir.join("home-mac.md"),
            "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 11:00 UTC · thread:t2 · project:goat2\n<!-- e:01JE9Z3A2B3C4D5E6F7G8H9J0L src:user observed:2026-12-02 scope:shared -->\n- Always keep CARGO_BUILD_JOBS=2 on shared lane machines.\n",
        )
        .unwrap();
        let _ = crate::memory::commands::dream_now(&svc_restarted, Some(false))
            .await
            .expect("second dream_now");
        let pending2 = svc_restarted
            .pending_l1_approval()
            .unwrap()
            .expect("second pending proposal");

        let mut sync_rx = svc_restarted.subscribe_sync_triggers();
        let approve_val = crate::memory::commands::approve_pending_l1(
            &svc_restarted,
            Some(pending2.run_id.clone()),
        )
        .await
        .expect("approve_pending_l1");
        let approve_res = approve_val.memory_pending_l1.expect("approve result");
        assert!(approve_res.approved);
        assert!(approve_res.applied);
        assert_eq!(
            approve_res.run_id.as_deref(),
            Some(pending2.run_id.as_str())
        );
        assert!(approve_res.revision.is_some());

        let mem_doc = svc_restarted
            .read_file("MEMORY.md".to_owned(), false)
            .await
            .expect("MEMORY.md committed");
        assert!(
            mem_doc
                .content
                .contains("Always keep CARGO_BUILD_JOBS=2 on shared lane machines.")
        );
        assert!(svc_restarted.pending_l1_approval().unwrap().is_none());
        assert!(
            svc_restarted
                .watch_status()
                .borrow()
                .pending_l1_approval
                .is_none()
        );
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));

        let runs = svc_restarted
            .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
            .await
            .expect("dreaming history runs");
        assert!(
            runs.iter()
                .any(|r| r.files.iter().any(|f| f.path == "MEMORY.md")),
            "approving pending L1 must record a Dreaming history run for MEMORY.md"
        );
    }

    #[tokio::test]
    async fn watcher_suppresses_remove_revert_forget_remote_sync_and_retention_and_exposes_tombstone_progress()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("open service");
        svc.register_trusted_peer("laptop-peer");
        // Seed the pre-existing expired episodic shard before starting the watcher so
        // `seed_from_disk()` tracks it and Step 4 exercises only `prune_expired_episodic`
        // without an unsuppressed raw external write.
        let old_dir = svc.memory_root().join("episodic/2025-01-01");
        fs::create_dir_all(&old_dir).unwrap();
        fs::write(
            old_dir.join("home-mac.md"),
            "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
        )
        .unwrap();
        svc.start_watcher(MemoryWatcherConfig {
            debounce: Duration::from_millis(60),
            history_coalesce: Duration::from_secs(300),
        })
        .expect("start watcher");

        // 1. Write then remove_file -> must NOT record a false "Edited/Removed outside GOAT" run.
        svc.write_file(EditRequest {
            path: "concepts/removable.md".to_owned(),
            content: "# Removable\n\nTemporary note.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write removable");
        let remove_run = svc
            .remove_file("concepts/removable.md".to_owned(), None, "ui")
            .await
            .expect("remove_file");

        // 2. Write a second file, forget it by path -> suppresses watcher and exposes
        //    tombstone_purge_progress on refresh_status_now().
        svc.write_file(EditRequest {
            path: "concepts/forgettable.md".to_owned(),
            content: "# Forgettable\n\nSecretly temporary fact.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write forgettable");
        let forget_res = svc
            .forget(ForgetRequest {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some("concepts/forgettable.md".to_owned()),
                actor: "ui".to_owned(),
                caller_thread_id: None,
            })
            .await
            .expect("forget");
        assert!(!forget_res.tombstone_id.is_empty());

        // 3. Revert the remove_file run (restores concepts/removable.md) then revert the revert
        //    (removes concepts/removable.md again via revert_run -> NotFound branch).
        let revert_restore = svc
            .revert_run(remove_run.run_id.clone(), None)
            .await
            .expect("revert restore");
        let revert_remove = svc
            .revert_run(revert_restore.revert_run_id.clone(), None)
            .await
            .expect("revert back to removed");
        assert!(
            revert_remove
                .restored_files
                .iter()
                .any(|p| p == "concepts/removable.md")
        );

        // 4. Prune an expired episodic shard via service facade -> suppresses watcher & syncs.
        let prune_res = svc
            .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
            .await
            .expect("prune expired episodic");
        assert_eq!(prune_res.pruned_shards, 1);

        // Wait past 2x watcher debounce to confirm no false external-editor runs appear.
        tokio::time::sleep(Duration::from_millis(220)).await;

        let runs = svc.list_history_runs(Some(50), None).await.expect("runs");
        let external_runs: Vec<&MemoryHistoryRun> = runs
            .iter()
            .filter(|r| r.actor == "external-editor")
            .collect();
        assert!(
            external_runs.is_empty(),
            "internal remove/revert/forget/prune must not create external-editor history runs: {external_runs:?}"
        );

        // 5. Status snapshot exposes tombstone_purge_progress for both forget and retention prune.
        let status = svc.refresh_status_now().await.expect("refresh_status_now");
        let progress = status
            .tombstone_purge_progress
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("tombstone purge progress present in MemoryStatusSnapshot");
        assert_eq!(progress.total_devices, 2);
        assert_eq!(progress.acked_devices, vec!["home-mac".to_owned()]);
        assert_eq!(progress.pending_devices, vec!["laptop-peer".to_owned()]);

        svc.shutdown();
    }

    #[tokio::test]
    async fn forget_and_remote_forget_scrub_persisted_receipts_across_unloaded_threads_and_cap_progress()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("open service");
        let thread_a = ThreadId::new("thread-persisted-a");
        let caller_a = test_caller("thread-persisted-a", "run-a1");

        // Record a fact and capture a search + read receipt for thread A, then persist to disk.
        svc.write_file(EditRequest {
            path: "concepts/sensitive-receipt.md".to_owned(),
            content: "# Sensitive\n\nSecret phrase OMEGA_RECEIPT_TOKEN_42.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write sensitive");
        let _ = mcp::handle_read(
            &svc,
            &caller_a,
            MemoryReadArgs {
                path: "concepts/sensitive-receipt.md".into(),
                include_history: Some(false),
            },
        )
        .await;
        svc.receipts()
            .save_thread_receipts(svc.memory_root(), &thread_a)
            .expect("persist thread A receipts");

        // Restart into a fresh MemoryService where thread A is NOT loaded in RAM!
        drop(svc);
        let svc2 = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("reopen service");
        assert!(!svc2.receipts().has_receipts(&thread_a));

        // UI forget (no caller thread) scrubs thread A's persisted `.receipts/thread-persisted-a.json`
        // even though thread A is not resident in RAM!
        svc2.forget(ForgetRequest {
            memory_id: None,
            sentence: Some("OMEGA_RECEIPT_TOKEN_42".into()),
            source_id: None,
            path: None,
            actor: "ui".to_owned(),
            caller_thread_id: None,
        })
        .await
        .expect("ui forget");

        let reloaded = svc2.receipts().receipts_for_thread(&thread_a);
        assert!(!reloaded.is_empty());
        assert!(
            reloaded.iter().all(|r| r.entries.iter().all(|e| {
                !e.excerpt
                    .as_deref()
                    .unwrap_or("")
                    .contains("OMEGA_RECEIPT_TOKEN_42")
            })),
            "UI forget must scrub persisted receipts across unloaded threads: {reloaded:?}"
        );

        // Verify tombstone_purge_progress is bounded on wire even when >MAX_TRACKED_TOMBSTONES exist.
        svc2.register_trusted_peer("laptop-peer");
        for i in 0..80u64 {
            svc2.register_tombstone_for_ack(&format!("tomb-{i:03}"), "home-mac", i + 1);
        }
        let status = svc2.refresh_status_now().await.expect("refresh status");
        assert!(
            status.tombstone_purge_progress.len() <= MAX_WIRE_TOMBSTONE_PURGE_PROGRESS,
            "wire tombstone_purge_progress must stay bounded (got {})",
            status.tombstone_purge_progress.len()
        );
    }

    #[tokio::test]
    async fn watcher_post_io_suppression_beats_reconcile_before_await_for_write_revert_and_prune() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("open service");

        // Seed an expired episodic shard BEFORE starting the watcher so `seed_from_disk()` tracks
        // it cleanly and Step 4 exercises only `prune_expired_episodic`.
        let old_dir = svc.memory_root().join("episodic/2025-01-01");
        fs::create_dir_all(&old_dir).expect("mkdir episodic");
        fs::write(
            old_dir.join("home-mac.md"),
            "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
        )
        .expect("seed episodic shard");

        svc.start_watcher(MemoryWatcherConfig {
            debounce: Duration::from_millis(60),
            history_coalesce: Duration::from_secs(300),
        })
        .expect("start watcher");

        let watcher = svc
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .expect("watcher started");
        let captured: Arc<Mutex<Vec<ExternalMemoryChange>>> = Arc::new(Mutex::new(Vec::new()));
        let in_hook = Arc::new(AtomicBool::new(false));
        let weak_svc = Arc::downgrade(&svc);
        let captured_for_hook = Arc::clone(&captured);
        let watcher_for_hook = Arc::clone(&watcher);
        svc.set_after_blocking_hook(Some(Arc::new(move || {
            if in_hook
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            let _reset = AtomicFlagResetGuard(Arc::clone(&in_hook));
            let changes = watcher_for_hook.reconcile_now_for_test();
            if !changes.is_empty() {
                captured_for_hook
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .extend(changes.clone());
                if let Some(svc_ref) = weak_svc.upgrade() {
                    svc_ref.handle_external_fs_changes(changes);
                }
            }
        })));

        // 1. write_file_v2 without ULID injection.
        svc.write_file_v2(
            EditRequest {
                path: "concepts/post-io-plain.md".to_owned(),
                content: "# Post-IO Plain\n\nWritten without ULID frontmatter.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            },
            WriteV2Options {
                ensure_ulid: false,
                ..WriteV2Options::default()
            },
        )
        .await
        .expect("write_file_v2 plain");

        // 2. write_file_v2 with ULID frontmatter injection.
        svc.write_file_v2(
            EditRequest {
                path: "concepts/post-io-ulid.md".to_owned(),
                content: "# Post-IO ULID\n\nWritten with ULID frontmatter.\n".to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            },
            WriteV2Options {
                ensure_ulid: true,
                ..WriteV2Options::default()
            },
        )
        .await
        .expect("write_file_v2 ulid");

        // 3. remove_file -> revert_run (restore) -> revert_run (remove again).
        let remove_run = svc
            .remove_file("concepts/post-io-plain.md".to_owned(), None, "ui")
            .await
            .expect("remove_file");
        let revert_restore = svc
            .revert_run(remove_run.run_id.clone(), None)
            .await
            .expect("revert restore");
        let revert_remove = svc
            .revert_run(revert_restore.revert_run_id.clone(), None)
            .await
            .expect("revert back to removed");
        assert!(
            revert_remove
                .restored_files
                .iter()
                .any(|p| p == "concepts/post-io-plain.md"),
            "expected revert_remove to include concepts/post-io-plain.md"
        );

        // 4. prune_expired_episodic.
        let prune_res = svc
            .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
            .await
            .expect("prune expired episodic");
        assert_eq!(prune_res.pruned_shards, 1);

        svc.set_after_blocking_hook(None);

        let captured_changes = captured.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let runs = svc.list_history_runs(Some(50), None).await.expect("runs");
        let external_runs: Vec<&MemoryHistoryRun> = runs
            .iter()
            .filter(|r| r.actor == "external-editor")
            .collect();

        svc.shutdown();

        assert!(
            captured_changes.is_empty(),
            "post-I/O watcher suppression must beat reconcile before .await returns; captured: {captured_changes:?}"
        );
        assert!(
            external_runs.is_empty(),
            "internal write_file_v2/remove/revert/prune must not record external-editor history runs: {external_runs:?}"
        );
    }

    #[tokio::test]
    async fn watcher_notifications_and_tracked_state_never_precede_durable_io_or_pollute_on_error()
    {
        use crate::memory::watcher::sha256_lf_hex;

        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
            .expect("open service");

        let old_dir = svc.memory_root().join("episodic/2025-01-01");
        fs::create_dir_all(&old_dir).expect("mkdir episodic");
        fs::write(
            old_dir.join("home-mac.md"),
            "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
        )
        .expect("seed episodic shard");

        svc.start_watcher(MemoryWatcherConfig::default())
            .expect("start watcher");
        let watcher = svc
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .expect("watcher started");
        let mut sync_rx = svc.subscribe_sync_triggers();

        // Write baseline file cleanly.
        let (baseline_edit, baseline_run) = svc
            .write_file_v2(
                EditRequest {
                    path: "concepts/durable.md".to_owned(),
                    content: "# Durable\n\nBaseline content.\n".to_owned(),
                    base_revision: None,
                    require_base_if_exists: false,
                    allow_shrink: false,
                    actor: "ui".to_owned(),
                    source: None,
                },
                WriteV2Options::default(),
            )
            .await
            .expect("write baseline");
        let baseline_run = baseline_run.expect("baseline write should record history run");
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
        let durable_abs = svc.memory_root().join("concepts/durable.md");
        let baseline_disk = fs::read_to_string(&durable_abs).expect("read baseline from disk");
        let baseline_sha = sha256_lf_hex(&baseline_disk);
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(baseline_sha.as_str())
        );

        // Failing write_file_v2 (Conflict) must not emit SyncTrigger or pollute tracked state.
        let conflict_write = svc
            .write_file_v2(
                EditRequest {
                    path: "concepts/durable.md".to_owned(),
                    content: "# Durable\n\nStale overwrite attempt.\n".to_owned(),
                    base_revision: Some("wrong-revision".to_owned()),
                    require_base_if_exists: true,
                    allow_shrink: false,
                    actor: "ui".to_owned(),
                    source: None,
                },
                WriteV2Options::default(),
            )
            .await;
        assert!(
            matches!(conflict_write, Err(MemoryError::Conflict { .. })),
            "expected Conflict on wrong base_revision, got {conflict_write:?}"
        );
        assert!(
            sync_rx.try_recv().is_err(),
            "failing write_file_v2 must not emit SyncTrigger"
        );
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(baseline_sha.as_str()),
            "failing write_file_v2 must not pollute tracked SHA-256"
        );

        // Failing revert_run (NotFound) must not emit SyncTrigger or pollute tracked state.
        let bogus_revert = svc.revert_run("run-does-not-exist".to_owned(), None).await;
        assert!(
            matches!(bogus_revert, Err(MemoryError::NotFound { .. })),
            "expected NotFound on bogus run_id, got {bogus_revert:?}"
        );
        assert!(
            sync_rx.try_recv().is_err(),
            "failing revert_run must not emit SyncTrigger"
        );
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(baseline_sha.as_str()),
            "failing revert_run must not pollute tracked SHA-256"
        );

        // Failing remove_file (Conflict) must not emit SyncTrigger or pollute tracked state.
        let conflict_remove = svc
            .remove_file(
                "concepts/durable.md".to_owned(),
                Some("wrong-revision".to_owned()),
                "ui",
            )
            .await;
        assert!(
            matches!(conflict_remove, Err(MemoryError::Conflict { .. })),
            "expected Conflict on remove_file with wrong base_revision, got {conflict_remove:?}"
        );
        assert!(
            sync_rx.try_recv().is_err(),
            "failing remove_file must not emit SyncTrigger"
        );
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(baseline_sha.as_str()),
            "failing remove_file must not pollute tracked SHA-256"
        );

        // Succeeding write_file_v2 (with ensure_ulid: true): when LocalWrite arrives, disk already
        // holds the durable new bytes and watcher tracked SHA-256 matches disk.
        let (_, updated_run) = svc
            .write_file_v2(
                EditRequest {
                    path: "concepts/durable.md".to_owned(),
                    content: "# Durable\n\nUpdated durable content.\n".to_owned(),
                    base_revision: Some(baseline_edit.revision),
                    require_base_if_exists: true,
                    allow_shrink: false,
                    actor: "ui".to_owned(),
                    source: None,
                },
                WriteV2Options {
                    ensure_ulid: true,
                    ..WriteV2Options::default()
                },
            )
            .await
            .expect("write_file_v2 update");
        let updated_run = updated_run.expect("update write should record history run");
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
        let updated_disk = fs::read_to_string(&durable_abs).expect("read updated durable.md");
        assert!(updated_disk.contains("Updated durable content."));
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(sha256_lf_hex(&updated_disk).as_str()),
            "tracked SHA-256 after write_file_v2 must match durable on-disk bytes"
        );

        // Succeeding revert_run (restore): when LocalWrite arrives, disk already holds the restored
        // bytes and watcher tracked SHA-256 matches disk.
        let revert_restore = svc
            .revert_run(updated_run.run_id, None)
            .await
            .expect("revert update to restore baseline");
        assert!(
            revert_restore
                .restored_files
                .iter()
                .any(|p| p == "concepts/durable.md")
        );
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
        let restored_disk = fs::read_to_string(&durable_abs).expect("read restored durable.md");
        assert_eq!(restored_disk, baseline_disk);
        assert_eq!(
            watcher
                .tracked_sha256_for_test("concepts/durable.md")
                .as_deref(),
            Some(sha256_lf_hex(&restored_disk).as_str()),
            "tracked SHA-256 after revert_run restore must match durable on-disk bytes"
        );

        // Succeeding revert_run (revert-removal): when LocalWrite arrives, disk returns NotFound
        // and watcher tracked SHA-256 is None.
        let revert_remove = svc
            .revert_run(baseline_run.run_id, None)
            .await
            .expect("revert baseline creation to remove file");
        assert!(
            revert_remove
                .restored_files
                .iter()
                .any(|p| p == "concepts/durable.md")
        );
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
        let removed_err = fs::read_to_string(&durable_abs).expect_err("file should be removed");
        assert_eq!(removed_err.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(
            watcher.tracked_sha256_for_test("concepts/durable.md"),
            None,
            "tracked SHA-256 after revert-removal must be None"
        );

        // Succeeding prune_expired_episodic: when LocalWrite arrives, disk already holds the
        // pruned provenance stub and watcher tracked SHA-256 matches disk.
        let prune_res = svc
            .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
            .await
            .expect("prune expired episodic");
        assert_eq!(prune_res.pruned_shards, 1);
        assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
        let pruned_disk = fs::read_to_string(old_dir.join("home-mac.md"))
            .expect("read pruned episodic shard from disk");
        assert!(pruned_disk.contains("<!-- pruned:"));
        assert_eq!(
            watcher
                .tracked_sha256_for_test("episodic/2025-01-01/home-mac.md")
                .as_deref(),
            Some(sha256_lf_hex(&pruned_disk).as_str()),
            "tracked SHA-256 after prune_expired_episodic must match durable on-disk bytes"
        );

        svc.shutdown();
    }
}
