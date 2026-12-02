//! Thread-safe host service owning [`goat2_memory::MemoryStore`], `spawn_blocking` execution,
//! 500ms-debounced status broadcasting, and periodic / post-ACK GC.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
use super::watcher::{
    ExternalMemoryChange, MemoryWatcherConfig, MemoryWatcherHandle, spawn_memory_watcher,
};

/// Periodic GC interval for sync journal cleanup and incremental SQLite vacuum.
const PERIODIC_GC_INTERVAL: Duration = Duration::from_secs(60);
/// Relative path of the per-device tombstone purge ACK tracker.
const TOMBSTONE_ACKS_REL_PATH: &str = ".sync/tombstone_acks.json";
/// Idle reaper poll interval for Bekko 10-minute auto-unload.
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
    extractor: Mutex<Option<EpisodicExtractor>>,
    watcher: Mutex<Option<MemoryWatcherHandle>>,
    dream_scheduler: Mutex<Option<DreamSchedulerHandle>>,
    peer_access: Mutex<Option<Arc<crate::ws::peer::PeerAccess>>>,
    tombstone_ack_lock: Mutex<()>,
    enabled: AtomicBool,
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
        let root = data_dir.join("memory");
        let store = MemoryStore::open(&root, device_id)?;
        let sanitized_device = store.device_id().to_owned();
        let bot_notes =
            UnifiedBotNotesStore::open(data_dir.clone()).map_err(map_bot_notes_init_error)?;
        let dream = Arc::new(MemoryDreamEngine::new(root.clone(), DreamConfig::default()));
        dream.set_leader_oracle(Arc::new(super::dream::LocalStandaloneLeaderOracle::new(
            sanitized_device.clone(),
        )));
        let model_manager = BekkoModelManager::new(data_dir.clone(), true);
        let mut initial_status = store.status_snapshot(memory_enabled, memory_sync_enabled)?;
        let initial_cursor = dream.cursor_store().load().unwrap_or_default();
        let initial_pending_l1 = dream.pending_l1_approval().ok().flatten();
        let mut initial_semantic = model_manager.status();
        initial_semantic.indexed_chunks = initial_semantic
            .indexed_chunks
            .max(initial_status.semantic.indexed_chunks);
        initial_status.memory_root_path = root.display().to_string();
        initial_status.semantic = initial_semantic;
        initial_status.episodic_retention = MemoryEpisodicRetention::Days90;
        initial_status.dream_enabled = true;
        initial_status.dream_require_l1_approval = true;
        initial_status.dream_leader_device = Some(sanitized_device.clone());
        initial_status.dream_pending_sessions = initial_cursor.completed_sessions_since_dream;
        initial_status.dream_last_run_at = initial_cursor.last_dream_at;
        initial_status.dream_stage = dream.current_stage().map(|s| s.as_str().to_owned());
        initial_status.has_git_dir = root.join(".git").exists();
        initial_status.pending_l1_approval = initial_pending_l1;
        initial_status.tombstone_purge_progress =
            compute_tombstone_purge_progress(&root, &sanitized_device);
        let (status_tx, _) = watch::channel(initial_status);
        let (sync_triggers, _) = broadcast::channel(64);
        let receipts = Arc::new(TurnMemoryReceiptStore::with_memory_root(root.clone()));
        Ok(Arc::new(Self {
            data_dir,
            memory_root: root,
            device_id: sanitized_device,
            store: Arc::new(Mutex::new(store)),
            receipts,
            bot_notes: Arc::new(bot_notes),
            dream,
            model_manager,
            extractor: Mutex::new(None),
            watcher: Mutex::new(None),
            dream_scheduler: Mutex::new(None),
            peer_access: Mutex::new(None),
            tombstone_ack_lock: Mutex::new(()),
            enabled: AtomicBool::new(memory_enabled),
            sync_enabled: AtomicBool::new(memory_sync_enabled),
            dream_enabled: AtomicBool::new(true),
            dream_require_l1_approval: AtomicBool::new(true),
            semantic_enabled: AtomicBool::new(true),
            episodic_retention: Mutex::new(MemoryEpisodicRetention::Days90),
            ceilings: Mutex::new(HashMap::new()),
            status_tx,
            status_dirty: Arc::new(Notify::new()),
            sync_triggers,
            background_started: AtomicBool::new(false),
        }))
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
                    && let Some(w) = svc
                        .watcher
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .as_ref()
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
        *guard = Some(handle);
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
        let res = self
            .run_blocking(move |s| s.revert_run(&run_id, target_path.as_deref(), "ui-revert"))
            .await?;
        for path in &res.restored_files {
            match self.read_file(path.clone(), false).await {
                Ok(doc) => self.notify_watcher_internal_write(path, &doc.content),
                Err(MemoryError::NotFound { .. }) => self.notify_watcher_internal_remove(path),
                Err(_) => {}
            }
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
        let removed_path = path.clone();
        let run = self
            .run_blocking(move |s| {
                if let Some(expected) = base_revision.as_deref() {
                    let current = s.read_file(&path, false)?;
                    if current.revision != expected {
                        return Err(MemoryError::Conflict {
                            current_revision: current.revision,
                            current_content: current.content,
                        });
                    }
                }
                s.remove_file(&path, &actor)
            })
            .await?;
        self.notify_watcher_internal_remove(&removed_path);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(run)
    }

    /// Executes a semantic model lifecycle action (`download | prewarm | unload | rebuild`).
    pub async fn handle_semantic_action(
        &self,
        action: &str,
    ) -> Result<MemorySemanticStatus, MemoryError> {
        match action.trim() {
            "download" => {
                let mm = Arc::clone(&self.model_manager);
                let res = mm.download_forced().await;
                let status = match res {
                    Ok(s) => s,
                    Err(_) => mm.status(),
                };
                self.mark_status_dirty();
                Ok(status)
            }
            "prewarm" => {
                let status = self.model_manager.prewarm();
                self.mark_status_dirty();
                Ok(status)
            }
            "unload" => {
                let status = self.model_manager.unload();
                self.mark_status_dirty();
                Ok(status)
            }
            "rebuild" => {
                let rebuilt = self.rebuild_index().await?;
                self.model_manager
                    .update_index_counts(rebuilt.indexed_files, 0);
                let status = self.model_manager.status();
                Ok(status)
            }
            other => Err(MemoryError::InvalidRequest(format!(
                "unsupported memory semantic action: {other}"
            ))),
        }
    }

    /// Returns the current wire [`MemorySemanticStatus`].
    pub fn semantic_status(&self) -> MemorySemanticStatus {
        self.model_manager.status()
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
        self.run_blocking(move |s| s.effective_prompt_preview_with(&opts))
            .await
    }

    /// Memory v2 hybrid search (Exact / 2-char Korean + FTS5 + Bekko semantic, RRF fused, with the
    /// absolute relevance gate). The semantic lane runs only while the Bekko embedder is loaded;
    /// otherwise the Exact + FTS5 lanes answer.
    pub async fn search_hybrid(
        &self,
        req: HybridSearchV2Request,
    ) -> Result<HybridSearchV2Result, MemoryError> {
        let mm = Arc::clone(&self.model_manager);
        self.run_blocking(move |s| mm.with_ready_embedder(|embedder| s.search_v2(req, embedder)))
            .await
    }

    /// Runs a batch of hybrid searches over one document load (per-turn recall query plans).
    pub async fn search_hybrid_batch(
        &self,
        reqs: Vec<HybridSearchV2Request>,
    ) -> Result<Vec<HybridSearchV2Result>, MemoryError> {
        let mm = Arc::clone(&self.model_manager);
        self.run_blocking(move |s| {
            mm.with_ready_embedder(|embedder| s.search_v2_batch(reqs, embedder))
        })
        .await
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

        // Bekko `a8m` 10-minute idle auto-unload reaper.
        drop(
            self.model_manager
                .start_idle_reaper(BEKKO_IDLE_REAPER_INTERVAL),
        );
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
    pub fn set_thread_ceiling(&self, thread_id: ThreadId, ceiling: MemoryAccessCeiling) {
        self.ceilings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(thread_id, ceiling);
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

    async fn run_blocking<F, T>(&self, f: F) -> Result<T, MemoryError>
    where
        F: FnOnce(&mut MemoryStore) -> Result<T, MemoryError> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = store.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut guard)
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
        let mut snap = self
            .run_blocking(move |s| s.status_snapshot(en, sync_en))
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
        semantic.indexed_chunks = semantic.indexed_chunks.max(snap.semantic.indexed_chunks);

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
        self.run_blocking(move |s| s.list_files(prefix.as_deref(), include_conflicts))
            .await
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
    /// typed `.history/runs.jsonl` record), then notifies the watcher and sync links.
    pub async fn write_file_v2(
        &self,
        req: EditRequest,
        opts: WriteV2Options,
    ) -> Result<(MemoryEditResult, Option<MemoryHistoryRun>), MemoryError> {
        let path_for_watcher = req.path.clone();
        let content_for_watcher = req.content.clone();
        let res = self
            .run_blocking(move |s| s.write_file_v2(req, opts))
            .await?;
        self.notify_watcher_internal_write(&path_for_watcher, &content_for_watcher);
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    fn notify_watcher_internal_write(&self, path: &str, content: &str) {
        if let Some(w) = self
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            w.notify_internal_write(path, content);
        }
    }

    fn notify_watcher_internal_remove(&self, path: &str) {
        if let Some(w) = self
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            w.notify_internal_remove(path);
        }
    }

    fn notify_watcher_internal_batch(&self, written: &[String], removed: &[String]) {
        if written.is_empty() && removed.is_empty() {
            return;
        }
        if let Some(w) = self
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            w.notify_internal_batch(written, removed);
        }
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
        let res = self.run_blocking(move |s| s.remember(req)).await?;
        if let Ok(doc) = self.read_file(res.path.clone(), false).await
            && let Some(w) = self
                .watcher
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
        {
            w.notify_internal_write(&res.path, &doc.content);
        }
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
        let (res, local_seq) = self
            .run_blocking(move |s| {
                let res = if restrict_bots {
                    let bot_scope = match allowed_bot_id.as_deref() {
                        Some(bid) => goat2_memory::forget::BotPurgeScope::OnlyBot(bid),
                        None => goat2_memory::forget::BotPurgeScope::None,
                    };
                    s.forget_with_bot_scope(req, bot_scope)?
                } else {
                    s.forget(req)?
                };
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq))
            })
            .await?;
        self.notify_watcher_internal_batch(&res.updated_files, &res.removed_files);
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
        let (res, local_seq) = self
            .run_blocking(move |s| {
                let res = s.prune_expired_episodic(retention, now)?;
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq))
            })
            .await?;
        if res.pruned_shards > 0 {
            self.notify_watcher_internal_batch(&res.modified_paths, &[]);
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
        let res = self.run_blocking(|s| s.rebuild_index()).await?;
        self.mark_status_dirty();
        Ok(res)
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
        let res = self
            .run_blocking(move |s| {
                let outcome = s.apply_remote_ops(&ops, now)?;
                let vec = s.version_vector()?;
                Ok((outcome, vec))
            })
            .await?;
        self.notify_watcher_internal_batch(&res.0.written_paths, &res.0.removed_paths);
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
        let (outcome, vec) = self
            .run_blocking(move |s| {
                let outcome =
                    s.apply_snapshot_chunk(&files, &forgotten_lines, &vector, is_final, now)?;
                let vec = s.version_vector()?;
                Ok((outcome, vec))
            })
            .await?;
        self.notify_watcher_internal_batch(&outcome.written_paths, &outcome.removed_paths);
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

    #[tokio::test]
    async fn mcp_handlers_and_context_capture_structured_turn_receipts_and_skip_refused_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");
        let caller = test_caller("thread-receipt-e2e", "run-alpha");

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
    }

    #[tokio::test]
    async fn service_facade_runs_dreaming_and_unified_bot_notes_end_to_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service");

        // Dreaming consolidation via MemoryService facade.
        let threads = vec![DreamThreadInput {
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

        // Mutate live v2 settings, create .git dir, record 2 pending sessions, update model counts.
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
        svc.model_manager().update_index_counts(17, 2);

        let refreshed = svc.refresh_status_now().await.expect("refresh_status_now");
        assert_eq!(
            refreshed.memory_root_path,
            svc.memory_root().display().to_string()
        );
        assert!(!refreshed.semantic.enabled);
        assert_eq!(refreshed.semantic.indexed_chunks, 17);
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
        let old_dir = svc.memory_root().join("episodic/2025-01-01");
        fs::create_dir_all(&old_dir).unwrap();
        fs::write(
            old_dir.join("home-mac.md"),
            "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
        )
        .unwrap();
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
}
