//! Thread-safe host service owning [`goat2_memory::MemoryStore`], `spawn_blocking` execution,
//! 500ms-debounced status broadcasting, and periodic / post-ACK GC.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use goat2_contracts::limits::MEMORY_STATUS_DEBOUNCE_MS;
use goat2_contracts::{
    BotNoteSearchResult, ChannelListBotNotesResult, MemoryAccessCeiling, MemoryCompactResult,
    MemoryDreamReport, MemoryEditResult, MemoryFileDocument, MemoryFileEntry, MemoryForgetResult,
    MemoryRebuildIndexResult, MemoryRememberResult, MemorySearchResult, MemorySnapshotFile,
    MemorySourceResult, MemoryStatusSnapshot, MemorySyncOp, MemorySyncPeerState,
    MemoryVersionVector, ThreadId, TurnMemoryReceipt,
};
use goat2_memory::{
    ApplyBatchOutcome, EditRequest, ForgetRequest, GcOutcome, MemoryError, MemorySnapshotChunkData,
    MemoryStore, RememberRequest, SearchRequest,
};
use tokio::sync::{Notify, broadcast, watch};

use super::access::LaunchMemoryCeiling;
use super::bot_notes::{BotNotesError, UnifiedBotNotesStore};
use super::dream::{
    DreamConfig, DreamScheduleConfig, DreamSchedulerHandle, DreamThreadInput, DreamTurnSource,
    MemoryDreamEngine, spawn_dream_scheduler,
};
use super::receipts::TurnMemoryReceiptStore;

/// Periodic GC interval for sync journal cleanup and incremental SQLite vacuum.
const PERIODIC_GC_INTERVAL: Duration = Duration::from_secs(60);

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
    memory_root: PathBuf,
    store: Arc<Mutex<MemoryStore>>,
    receipts: Arc<TurnMemoryReceiptStore>,
    bot_notes: Arc<UnifiedBotNotesStore>,
    dream: Arc<MemoryDreamEngine>,
    enabled: AtomicBool,
    sync_enabled: AtomicBool,
    ceilings: Mutex<HashMap<ThreadId, MemoryAccessCeiling>>,
    status_tx: watch::Sender<MemoryStatusSnapshot>,
    status_dirty: Arc<Notify>,
    sync_triggers: broadcast::Sender<SyncTrigger>,
    receipt_tx: broadcast::Sender<TurnMemoryReceipt>,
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
        let bot_notes = UnifiedBotNotesStore::open(data_dir).map_err(map_bot_notes_init_error)?;
        let dream = Arc::new(MemoryDreamEngine::new(root.clone(), DreamConfig::default()));
        let initial_status = store.status_snapshot(memory_enabled, memory_sync_enabled)?;
        let (status_tx, _) = watch::channel(initial_status);
        let (sync_triggers, _) = broadcast::channel(64);
        let (receipt_tx, _) = broadcast::channel(128);
        Ok(Arc::new(Self {
            memory_root: root,
            store: Arc::new(Mutex::new(store)),
            receipts: Arc::new(TurnMemoryReceiptStore::new()),
            bot_notes: Arc::new(bot_notes),
            dream,
            enabled: AtomicBool::new(memory_enabled),
            sync_enabled: AtomicBool::new(memory_sync_enabled),
            ceilings: Mutex::new(HashMap::new()),
            status_tx,
            status_dirty: Arc::new(Notify::new()),
            sync_triggers,
            receipt_tx,
            background_started: AtomicBool::new(false),
        }))
    }

    /// Root directory of the markdown memory store (`<data_dir>/memory`).
    pub fn memory_root(&self) -> &Path {
        &self.memory_root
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

    /// Subscribes to live finalized [`TurnMemoryReceipt`] emissions across all threads.
    pub fn subscribe_turn_receipts(&self) -> broadcast::Receiver<TurnMemoryReceipt> {
        self.receipt_tx.subscribe()
    }

    /// Finalizes `turn_id` on `thread_id`: clears the active turn binding, and — only when the
    /// turn actually consumed or wrote memory — broadcasts the receipt and persists the thread's
    /// receipts atomically under `<memory_root>/.receipts/<thread>.json`.
    pub async fn finalize_turn_receipt(
        &self,
        thread_id: &ThreadId,
        turn_id: &str,
    ) -> Option<TurnMemoryReceipt> {
        self.receipts.end_turn(thread_id);
        let receipt = self.receipts.receipt_for_turn(thread_id, turn_id)?;
        if !super::receipts::has_activity(&receipt) {
            return None;
        }
        let _ = self.receipt_tx.send(receipt.clone());
        let receipts = Arc::clone(&self.receipts);
        let root = self.memory_root.clone();
        let tid = thread_id.clone();
        match tokio::task::spawn_blocking(move || {
            receipts.persist_thread_receipts_merged(&root, &tid)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(thread = %thread_id, turn = %turn_id, %err, "failed to persist turn memory receipt");
            }
            Err(err) => {
                tracing::warn!(thread = %thread_id, turn = %turn_id, %err, "turn memory receipt persistence worker failed");
            }
        }
        Some(receipt)
    }

    /// Loads persisted turn memory receipts for `thread_id` off the async worker.
    pub async fn load_thread_receipts(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Vec<TurnMemoryReceipt>, MemoryError> {
        let receipts = Arc::clone(&self.receipts);
        let root = self.memory_root.clone();
        let tid = thread_id.clone();
        tokio::task::spawn_blocking(move || receipts.load_thread_receipts(&root, &tid))
            .await
            .map_err(|e| {
                MemoryError::Io(std::io::Error::other(format!(
                    "turn memory receipt loader failed: {e}"
                )))
            })?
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

    /// Reads a bot's brief/MCP notes snapshot from canonical `memory/bots/<bot_id>/MEMORY.md`
    /// (falling back to legacy `bots/<bot_id>/MEMORY.md`) with unified CJK/BM25 recall.
    pub async fn snapshot_bot_notes_unified(
        &self,
        bot_id: String,
        query: String,
    ) -> Result<crate::bot::notes::NotesSnapshot, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.snapshot_bot_notes(&bot_id, &query))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Appends or replaces a standing note for `bot_id` under canonical
    /// `memory/bots/<bot_id>/MEMORY.md` (migrating legacy notes seamlessly), refusing secrets and
    /// refreshing the derived BM25/FTS5 CJK index.
    pub async fn append_bot_note_unified(
        &self,
        bot_id: String,
        note: String,
        day: String,
        source: Option<String>,
        replaces: Option<String>,
    ) -> Result<crate::bot::notes::Saved, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || {
            store.append_bot_note(&bot_id, &note, &day, source.as_deref(), replaces.as_deref())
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
                if let Ok(snap) = svc.refresh_status_now().await {
                    let _ = svc.status_tx.send(snap);
                }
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
        if prev_en != memory_enabled || prev_sync != memory_sync_enabled {
            self.mark_status_dirty();
            if !prev_sync && memory_sync_enabled {
                let _ = self
                    .sync_triggers
                    .send(SyncTrigger::SyncNow { device_id: None });
            }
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
        let snap = self
            .run_blocking(move |s| s.status_snapshot(en, sync_en))
            .await?;
        let _ = self.status_tx.send(snap.clone());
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
        let res = self.run_blocking(move |s| s.write_file(req)).await?;
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    pub async fn remember(
        &self,
        req: RememberRequest,
    ) -> Result<MemoryRememberResult, MemoryError> {
        let res = self.run_blocking(move |s| s.remember(req)).await?;
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    pub async fn forget(&self, req: ForgetRequest) -> Result<MemoryForgetResult, MemoryError> {
        let res = self.run_blocking(move |s| s.forget(req)).await?;
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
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
        let res = self
            .run_blocking(move |s| {
                let outcome = s.apply_remote_ops(&ops, now)?;
                let vec = s.version_vector()?;
                Ok((outcome, vec))
            })
            .await?;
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
        let vec = self
            .run_blocking(move |s| {
                s.apply_snapshot_chunk(&files, &forgotten_lines, &vector, is_final, now)?;
                s.version_vector()
            })
            .await?;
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

    async fn wait_until(label: &str, mut cond: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for: {label}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn create_test_thread(
        host: &crate::core::Host,
        thread_id: &str,
        kind: ThreadKind,
        cwd: &str,
    ) -> ThreadId {
        let tid = ThreadId::new(thread_id);
        let provider_id = goat2_contracts::ProviderInstanceId::new("codex");
        host.store()
            .create(
                &tid,
                goat2_contracts::ThreadCreated {
                    kind,
                    title: format!("Test {thread_id}"),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine: goat2_contracts::EngineConfig {
                        provider_instance_id: provider_id.clone(),
                        model_selection: goat2_contracts::ModelSelection {
                            instance_id: provider_id,
                            model: "gpt-5".into(),
                            options: None,
                        },
                        runtime_mode: goat2_contracts::RuntimeMode::Auto,
                        cwd: cwd.to_owned(),
                    },
                    follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                },
            )
            .expect("create thread");
        tid
    }

    async fn send_user_message(
        host: &crate::core::Host,
        tid: &ThreadId,
        client_request_id: &str,
        text: &str,
    ) {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        assert!(host.send(
            tid,
            crate::core::actor::Msg::Input(
                crate::core::actor::NewInput {
                    caller_run: None,
                    from: goat2_contracts::InputSource::User,
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    text: text.to_owned(),
                    attachments: Vec::new(),
                    mode: None,
                    client_request_id: client_request_id.to_owned(),
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                },
                reply_tx,
            ),
        ));
        reply_rx.await.expect("actor reply").expect("input ack");
    }

    #[tokio::test]
    async fn actor_emits_and_persists_turn_memory_receipt_only_when_memory_used() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = crate::store::LaneAStore::open(dir.path()).expect("open store");
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript {
                auto_finish: false,
                ..Default::default()
            },
        ));
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "t".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(dir.path()).expect("stall"),
        )
        .expect("open host");
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.expect("start host");

        let mut receipt_rx = host.memory().subscribe_turn_receipts();
        let cwd = dir.path().display().to_string();

        // 1. Turn with NO memory injected and NO memory MCP tool calls -> NO receipt emitted or persisted.
        let unused_tid = create_test_thread(&host, "thread-mem-unused", ThreadKind::User, &cwd);
        send_user_message(&host, &unused_tid, "req-unused-1", "Hello without memory").await;
        wait_until("unused turn running", || {
            host.runtime_of(&unused_tid)
                .and_then(|rt| rt.active_run)
                .is_some()
        })
        .await;
        let unused_run_id = host
            .runtime_of(&unused_tid)
            .and_then(|rt| rt.active_run)
            .expect("active run");
        assert_eq!(
            host.memory().receipts().active_turn(&unused_tid).as_deref(),
            Some(unused_run_id.as_str())
        );
        assert!(fake.finish_turn(&unused_tid, "plain reply"));
        wait_until("unused turn finished", || {
            host.runtime_of(&unused_tid)
                .is_none_or(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(host.memory().receipts().active_turn(&unused_tid).is_none());
        assert!(
            host.memory()
                .turn_receipt(&unused_tid, unused_run_id.as_str())
                .is_none(),
            "turn without memory activity must not create a receipt"
        );
        assert!(
            matches!(
                receipt_rx.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "turn without memory activity must not broadcast a receipt"
        );
        let unused_loaded = host
            .memory()
            .load_thread_receipts(&unused_tid)
            .await
            .expect("load unused receipts");
        assert!(unused_loaded.is_empty());

        // 2. Seed L1 MEMORY.md -> new session injects `<goat_memory>` and records/emits Provided receipt.
        host.memory()
            .write_file(EditRequest {
                path: "MEMORY.md".into(),
                content: "# Memory\n\n- Prefer deterministic CI pipelines.\n".into(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "test".into(),
                source: None,
            })
            .await
            .expect("seed MEMORY.md");

        let used_tid = create_test_thread(&host, "thread-mem-used", ThreadKind::User, &cwd);
        send_user_message(&host, &used_tid, "req-used-1", "Check my preferences").await;
        wait_until("used turn 1 running", || {
            host.runtime_of(&used_tid)
                .and_then(|rt| rt.active_run)
                .is_some()
        })
        .await;
        let run1_id = host
            .runtime_of(&used_tid)
            .and_then(|rt| rt.active_run)
            .expect("run 1");
        assert!(fake.finish_turn(&used_tid, "noted"));
        wait_until("used turn 1 finished", || {
            host.runtime_of(&used_tid)
                .is_none_or(|rt| rt.active_run.is_none())
        })
        .await;

        let emitted1 = tokio::time::timeout(Duration::from_secs(2), receipt_rx.recv())
            .await
            .expect("receipt broadcast 1")
            .expect("receipt channel open");
        assert_eq!(emitted1.thread_id, used_tid.as_str());
        assert_eq!(emitted1.turn_id, run1_id.as_str());
        assert!(
            emitted1
                .entries
                .iter()
                .any(|e| e.kind == TurnMemoryEntryKind::Provided
                    && e.source.as_deref() == Some("MEMORY.md")),
            "expected Provided entry for MEMORY.md: {emitted1:?}"
        );
        let envelope1 = to_turn_memory_envelope(&emitted1);
        assert_eq!(envelope1["turnMemory"]["turnId"], run1_id.as_str());

        // 3. Second turn on SAME warm session without memory MCP calls -> NO receipt emitted.
        send_user_message(&host, &used_tid, "req-used-2", "Just chatting").await;
        wait_until("used turn 2 running", || {
            host.runtime_of(&used_tid)
                .and_then(|rt| rt.active_run)
                .is_some()
        })
        .await;
        let run2_id = host
            .runtime_of(&used_tid)
            .and_then(|rt| rt.active_run)
            .expect("run 2");
        assert!(fake.finish_turn(&used_tid, "chat reply"));
        wait_until("used turn 2 finished", || {
            host.runtime_of(&used_tid)
                .is_none_or(|rt| rt.active_run.is_none())
        })
        .await;
        assert!(
            host.memory()
                .turn_receipt(&used_tid, run2_id.as_str())
                .is_none()
        );
        assert!(matches!(
            receipt_rx.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        // 4. Third turn on SAME warm session invoking memory MCP write + search -> emitted & persisted.
        send_user_message(&host, &used_tid, "req-used-3", "Remember workspace policy").await;
        wait_until("used turn 3 running", || {
            host.runtime_of(&used_tid)
                .and_then(|rt| rt.active_run)
                .is_some()
        })
        .await;
        let run3_id = host
            .runtime_of(&used_tid)
            .and_then(|rt| rt.active_run)
            .expect("run 3");
        let caller = Caller {
            thread_id: used_tid.clone(),
            run_id: run3_id.clone(),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let rem = mcp::handle_remember(
            host.memory(),
            &caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Always keep release artifacts reproducible.".into(),
                memory_id: Some("pref-repro".into()),
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
            },
            None,
        )
        .await;
        assert!(matches!(rem, SurfaceResult::Ok { .. }));
        let search = mcp::handle_search(
            host.memory(),
            &caller,
            MemorySearchArgs {
                query: "reproducible".into(),
                scope: Some(MemoryScope::User),
                project_key: None,
                thread_id: None,
                limit: Some(5),
            },
        )
        .await;
        assert!(matches!(search, SurfaceResult::Ok { .. }));
        assert!(fake.finish_turn(&used_tid, "saved"));
        wait_until("used turn 3 finished", || {
            host.runtime_of(&used_tid)
                .is_none_or(|rt| rt.active_run.is_none())
        })
        .await;

        let emitted3 = tokio::time::timeout(Duration::from_secs(2), receipt_rx.recv())
            .await
            .expect("receipt broadcast 3")
            .expect("receipt channel open");
        assert_eq!(emitted3.turn_id, run3_id.as_str());
        assert!(
            emitted3
                .entries
                .iter()
                .any(|e| e.kind == TurnMemoryEntryKind::Write)
        );
        assert!(
            emitted3
                .entries
                .iter()
                .any(|e| e.kind == TurnMemoryEntryKind::Recalled)
        );

        // 5. Verify disk persistence survived and merges cleanly across a simulated restart.
        let fresh_store = TurnMemoryReceiptStore::new();
        let reloaded = fresh_store
            .load_thread_receipts(host.memory().memory_root(), &used_tid)
            .expect("reload receipts from disk");
        let turn_ids: Vec<&str> = reloaded.iter().map(|r| r.turn_id.as_str()).collect();
        assert_eq!(turn_ids, vec![run1_id.as_str(), run3_id.as_str()]);

        let restarted_svc =
            MemoryService::open(dir.path().to_path_buf(), "dev-restart", true, false)
                .expect("reopen memory service");
        restarted_svc.begin_turn_receipt(&used_tid, "run-after-restart");
        restarted_svc.receipts().record_write(
            &used_tid,
            Some("run-after-restart"),
            Some("mem-post-restart"),
            "MEMORY.md",
            Some("user"),
            "rev-post",
            Some("Post-restart write"),
        );
        assert!(
            restarted_svc
                .finalize_turn_receipt(&used_tid, "run-after-restart")
                .await
                .is_some()
        );
        let merged = TurnMemoryReceiptStore::new()
            .load_thread_receipts(host.memory().memory_root(), &used_tid)
            .expect("reload merged receipts");
        let merged_ids: Vec<&str> = merged.iter().map(|r| r.turn_id.as_str()).collect();
        assert_eq!(
            merged_ids,
            vec![run1_id.as_str(), run3_id.as_str(), "run-after-restart"]
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn host_starts_dream_scheduler_consolidates_eligible_threads_and_shuts_down_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = crate::store::LaneAStore::open(dir.path()).expect("open store");
        let mut opts = crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().display().to_string(),
        );
        opts.dream_schedule = Some(DreamScheduleConfig {
            interval: Duration::from_secs(3600),
            min_cooldown: Duration::ZERO,
            dream_config: DreamConfig::default(),
        });
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(dir.path()).expect("stall"),
        )
        .expect("open host");
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.expect("start host");

        let scheduler = host
            .dream_scheduler()
            .expect("Host::start must start dream scheduler");
        assert!(
            !scheduler.is_finished(),
            "dream scheduler should be running"
        );

        let cwd = dir.path().display().to_string();
        // 1. Eligible User thread -> should be consolidated into MEMORY.md.
        let user_tid = create_test_thread(&host, "thread-dream-user", ThreadKind::User, &cwd);
        host.store()
            .append(
                &user_tid,
                vec![goat2_contracts::LogEvent::InputAccepted(
                    goat2_contracts::InputAccepted {
                        input_id: goat2_contracts::InputId::new("in-dream-user-1"),
                        from: goat2_contracts::InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "We always prefer cargo workspace checks and strict rustfmt before merging."
                            .into(),
                        attachments: Vec::new(),
                        mode: goat2_contracts::InputMode::Followup,
                        client_request_id: "req-dream-user-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: true,
                    },
                )],
            )
            .expect("append user input");

        // 2. Worker thread (kind ceiling = Read) -> MUST NOT be consolidated.
        let worker_tid = create_test_thread(&host, "thread-dream-worker", ThreadKind::Worker, &cwd);
        host.store()
            .append(
                &worker_tid,
                vec![goat2_contracts::LogEvent::InputAccepted(
                    goat2_contracts::InputAccepted {
                        input_id: goat2_contracts::InputId::new("in-dream-worker-1"),
                        from: goat2_contracts::InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "Always prefer worker-only-canary-token for isolated workers.".into(),
                        attachments: Vec::new(),
                        mode: goat2_contracts::InputMode::Followup,
                        client_request_id: "req-dream-worker-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: true,
                    },
                )],
            )
            .expect("append worker input");

        // 3. Privacy-narrowed User thread (explicit ceiling = Read) -> MUST NOT be consolidated.
        let private_tid = create_test_thread(&host, "thread-dream-private", ThreadKind::User, &cwd);
        host.memory()
            .set_thread_ceiling(private_tid.clone(), MemoryAccessCeiling::Read);
        host.store()
            .append(
                &private_tid,
                vec![goat2_contracts::LogEvent::InputAccepted(
                    goat2_contracts::InputAccepted {
                        input_id: goat2_contracts::InputId::new("in-dream-private-1"),
                        from: goat2_contracts::InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: "Always prefer private-only-canary-token for restricted threads."
                            .into(),
                        attachments: Vec::new(),
                        mode: goat2_contracts::InputMode::Followup,
                        client_request_id: "req-dream-private-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: true,
                    },
                )],
            )
            .expect("append private input");

        scheduler.trigger_now();
        wait_until("first dream cycle completes", || {
            scheduler.last_report().is_some()
        })
        .await;
        let report1 = scheduler.last_report().expect("first report");
        assert_eq!(report1.status, MemoryDreamStatus::Completed);
        assert_eq!(report1.threads_scanned, 1);
        assert!(report1.facts_written >= 1);

        let mem_doc = host
            .memory()
            .read_file("MEMORY.md".into(), false)
            .await
            .expect("MEMORY.md created by dream cycle");
        assert!(mem_doc.content.contains("strict rustfmt"));
        assert!(!mem_doc.content.contains("worker-only-canary-token"));
        assert!(!mem_doc.content.contains("private-only-canary-token"));

        // Disabling memory skips subsequent dream cycles without writing.
        host.memory().update_settings(false, false);
        let first_run_id = report1.run_id.clone();
        scheduler.trigger_now();
        wait_until("disabled dream cycle skips", || {
            scheduler
                .last_report()
                .is_some_and(|r| r.run_id != first_run_id)
        })
        .await;
        let report2 = scheduler.last_report().expect("second report");
        assert_eq!(report2.status, MemoryDreamStatus::Skipped);

        // Host::shutdown cleanly cancels and stops the dream scheduler without hanging.
        tokio::time::timeout(Duration::from_secs(5), host.shutdown())
            .await
            .expect("Host::shutdown must complete cleanly without hanging");
        assert!(
            scheduler.is_finished(),
            "dream scheduler task must finish during Host::shutdown"
        );
        assert!(
            host.dream_scheduler().is_none(),
            "Host::shutdown must clear the dream scheduler handle"
        );
    }
}
