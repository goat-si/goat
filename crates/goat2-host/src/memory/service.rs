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
}
