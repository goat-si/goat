//! Internal Megazord coordinator (`MegazordInner`) state, wake delivery, surface focus & sockets.
//!
//! Enforces strict non-nested lock ordering: no two subsystem mutexes are ever held at the same
//! time, and foreign [`NativeClientWakeListener`] callbacks and drops execute unlocked inside
//! `catch_unwind`.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Instant;

use goat2_client_core::pipeline::NativeClientRuntime;

use crate::cache::{CacheWriteClass, CacheWriteOp, ConversationCache};
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCard};
use crate::composer_outbox_ffi::ComposerOutboxHandle;
use crate::core_platform_ffi::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, PreferencesStoreHandle,
};
use crate::domains_mvp_ffi::{
    DiffReadStoreHandle, FilesStoreHandle, PrStoreHandle, TerminalStoreHandle,
    default_diff_parse_config,
};
use crate::domains_parity_ffi::{
    GitWriteStoreHandle, LiveViewStoreHandle, MediaStudioStoreHandle, MemoryStoreHandle,
    NotesStoreHandle,
};
use crate::engine::ClientCoreEngine;
use crate::markdown_ffi::{FfiMarkdownSnapshot, StreamingMarkdownSession};
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_transport_ffi::PenTransportManager;
use crate::rpc_ffi::{FfiRpcAttachOutcome, HostRpcClientHandle};
use crate::supervisor_ffi::{FfiSupervisorCommand, SupervisorHandle};
use crate::thread_session_ffi::{FfiClientSurface, ThreadSessionHandle};
use crate::workspace_ffi::WorkspaceHandle;

pub(crate) const MAX_DIRTY_SHELL_CARDS: usize = 2_048;
pub(crate) const MAX_KNOWN_SHELL_CARDS: usize = 4_096;
pub(crate) const MAX_BUFFERED_VISIBLE_META: usize = 256;
const MAX_DEFERRED_SUPERVISOR_COMMANDS: usize = 64;
const MAX_PENDING_DB_BASELINES: usize = 128;
const MAX_TRACKED_BASELINE_SCOPES: usize = 512;

use super::convert::{surface_to_thread_key_core, surface_to_thread_key_ffi};
use super::metrics::AtomicBoundaryMetrics;
use super::types::{
    FfiNativeClientConfig, FfiNativeClientError, FfiNativeWakeSignal, NativeClientWakeListener,
};

pub(crate) struct PendingWake {
    listener: Arc<dyn NativeClientWakeListener>,
    signal: FfiNativeWakeSignal,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BufferedVisibleMeta {
    pub(crate) item_id: String,
    pub(crate) first_offset_utf16: u64,
    pub(crate) is_final: bool,
}

pub(crate) struct RuntimeState {
    pub(crate) runtime: NativeClientRuntime,
    next_listener_id: u64,
    listener: Option<(u64, Arc<dyn NativeClientWakeListener>)>,
    pub(crate) wake_armed: bool,
    pub(crate) wake_generation: u64,
    touch_seq: u64,
    pub(crate) dirty_shell_cards: BTreeMap<(String, String), (u64, FfiShellCard)>,
    pub(crate) known_shell_cards: BTreeMap<(String, String), (u64, bool, bool)>,
    pub(crate) buffered_visible_meta: BTreeMap<(String, String), (u64, BufferedVisibleMeta)>,
    pub(crate) deferred_supervisor_commands: VecDeque<FfiSupervisorCommand>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            runtime: NativeClientRuntime::new(),
            next_listener_id: 0,
            listener: None,
            wake_armed: true,
            wake_generation: 0,
            touch_seq: 0,
            dirty_shell_cards: BTreeMap::new(),
            known_shell_cards: BTreeMap::new(),
            buffered_visible_meta: BTreeMap::new(),
            deferred_supervisor_commands: VecDeque::new(),
        }
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    pub(crate) fn insert_known_shell_card(
        &mut self,
        key: (String, String),
        is_running: bool,
        needs_you: bool,
    ) -> Option<(bool, bool)> {
        if !self.known_shell_cards.contains_key(&key)
            && self.known_shell_cards.len() >= MAX_KNOWN_SHELL_CARDS
            && let Some(oldest) = self
                .known_shell_cards
                .iter()
                .min_by_key(|(_, (t, _, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.known_shell_cards.remove(&oldest);
        }
        let touch = self.next_touch();
        self.known_shell_cards
            .insert(key, (touch, is_running, needs_you))
            .map(|(_, r, n)| (r, n))
    }

    pub(crate) fn insert_dirty_shell_card(&mut self, key: (String, String), card: FfiShellCard) {
        if !self.dirty_shell_cards.contains_key(&key)
            && self.dirty_shell_cards.len() >= MAX_DIRTY_SHELL_CARDS
            && let Some(oldest) = self
                .dirty_shell_cards
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.dirty_shell_cards.remove(&oldest);
        }
        let touch = self.next_touch();
        self.dirty_shell_cards.insert(key, (touch, card));
    }

    pub(crate) fn requeue_dirty_shell_card_if_absent(
        &mut self,
        key: (String, String),
        card: FfiShellCard,
    ) {
        if self.dirty_shell_cards.contains_key(&key) {
            return;
        }
        self.insert_dirty_shell_card(key, card);
    }

    pub(crate) fn upsert_buffered_visible_meta(
        &mut self,
        key: (String, String),
        item_id: String,
        first_offset_utf16: u64,
        is_final: bool,
    ) {
        let touch = self.next_touch();
        if let Some((entry_touch, meta)) = self.buffered_visible_meta.get_mut(&key) {
            *entry_touch = touch;
            meta.is_final |= is_final;
            return;
        }
        if self.buffered_visible_meta.len() >= MAX_BUFFERED_VISIBLE_META
            && let Some(oldest) = self
                .buffered_visible_meta
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.buffered_visible_meta.remove(&oldest);
        }
        self.buffered_visible_meta.insert(
            key,
            (
                touch,
                BufferedVisibleMeta {
                    item_id,
                    first_offset_utf16,
                    is_final,
                },
            ),
        );
    }

    pub(crate) fn push_deferred_supervisor_command(&mut self, cmd: FfiSupervisorCommand) {
        if self.deferred_supervisor_commands.len() >= MAX_DEFERRED_SUPERVISOR_COMMANDS {
            self.deferred_supervisor_commands.pop_front();
        }
        self.deferred_supervisor_commands.push_back(cmd);
    }

    pub(crate) fn take_wake(&mut self) -> Option<PendingWake> {
        let pending = self.runtime.pending_changes();
        if pending == 0 || !self.wake_armed {
            return None;
        }
        let (_, listener) = self.listener.as_ref()?;
        self.wake_armed = false;
        self.wake_generation = self.wake_generation.saturating_add(1);
        Some(PendingWake {
            listener: Arc::clone(listener),
            signal: FfiNativeWakeSignal {
                revision: self.runtime.revision(),
                pending_changes: pending,
            },
            generation: self.wake_generation,
        })
    }

    fn rearm_if_generation(&mut self, generation: u64) {
        if self.wake_generation == generation {
            self.wake_armed = true;
        }
    }
}

pub(crate) struct ActiveMarkdownSlot {
    pub(crate) environment_id: String,
    pub(crate) thread_id: String,
    pub(crate) item_id: Option<String>,
    pub(crate) session: Arc<StreamingMarkdownSession>,
}

struct DbPersistQueue {
    /// Bounded coalesced conversation baseline writes (keyed by scope -> `(touch, submitted_gen, seq, payload)`).
    baselines: BTreeMap<String, (u64, u64, u64, Vec<u8>)>,
    /// Bounded monotonic high-water committed sequence per scope (`scope -> (touch, highest_seq)`),
    /// preventing delayed offloaded writes from regressing newer synchronous writes.
    committed_seqs: BTreeMap<String, (u64, u64)>,
    touch_seq: u64,
    flush_dirty_cards: bool,
    in_flight: bool,
    shutdown: bool,
}

impl DbPersistQueue {
    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    fn committed_seq(&self, scope: &str) -> Option<u64> {
        self.committed_seqs.get(scope).map(|(_, seq)| *seq)
    }

    fn record_committed_seq(&mut self, scope: &str, seq: u64) {
        let touch = self.next_touch();
        if let Some((entry_touch, existing)) = self.committed_seqs.get_mut(scope) {
            *entry_touch = touch;
            if seq > *existing {
                *existing = seq;
            }
            return;
        }
        if self.committed_seqs.len() >= MAX_TRACKED_BASELINE_SCOPES
            && let Some(oldest) = self
                .committed_seqs
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.committed_seqs.remove(&oldest);
        }
        self.committed_seqs.insert(scope.to_owned(), (touch, seq));
    }
}

struct DbPersistShared {
    queue: Mutex<DbPersistQueue>,
    work_cv: Condvar,
    idle_cv: Condvar,
}

/// Dedicated lazy single-thread SQLite persistence worker offloading blocking WAL writes off the
/// 2-thread Pen Tokio worker pool (`goat-pen-rs`) so heartbeats and frames never stall.
pub(crate) struct DbPersistWorker {
    shared: Arc<DbPersistShared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl DbPersistWorker {
    fn new() -> Self {
        Self {
            shared: Arc::new(DbPersistShared {
                queue: Mutex::new(DbPersistQueue {
                    baselines: BTreeMap::new(),
                    committed_seqs: BTreeMap::new(),
                    touch_seq: 0,
                    flush_dirty_cards: false,
                    in_flight: false,
                    shutdown: false,
                }),
                work_cv: Condvar::new(),
                idle_cv: Condvar::new(),
            }),
            thread: Mutex::new(None),
        }
    }

    fn ensure_started(&self, inner_weak: &Weak<MegazordInner>) {
        let mut guard = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let weak = Weak::clone(inner_weak);
        if let Ok(handle) = std::thread::Builder::new()
            .name("goat-db-writer".into())
            .spawn(move || db_persist_worker_loop(shared, weak))
        {
            *guard = Some(handle);
        }
    }

    pub(crate) fn enqueue_conversation_baseline(
        &self,
        inner_weak: &Weak<MegazordInner>,
        scope: String,
        submitted_gen: u64,
        seq: u64,
        payload: Vec<u8>,
    ) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.shutdown {
                return;
            }
            if q.committed_seq(&scope)
                .is_some_and(|committed| seq < committed)
            {
                return;
            }
            if let Some((_, existing_gen, existing_seq, _)) = q.baselines.get(&scope)
                && (*existing_gen > submitted_gen
                    || (*existing_gen == submitted_gen && *existing_seq > seq))
            {
                return;
            }
            if !q.baselines.contains_key(&scope)
                && q.baselines.len() >= MAX_PENDING_DB_BASELINES
                && let Some(oldest) = q
                    .baselines
                    .iter()
                    .min_by_key(|(_, (t, _, _, _))| *t)
                    .map(|(k, _)| k.clone())
            {
                q.baselines.remove(&oldest);
            }
            let touch = q.next_touch();
            q.baselines
                .insert(scope, (touch, submitted_gen, seq, payload));
            self.shared.work_cv.notify_one();
        }
        self.ensure_started(inner_weak);
    }

    /// Execute a synchronous baseline write serialized against offloaded writes for the same scope,
    /// discarding any older queued offloaded baseline and rejecting stale sequences.
    pub(crate) fn write_conversation_baseline_sync(
        &self,
        inner: &MegazordInner,
        scope: String,
        conv_gen: u64,
        seq: u64,
        payload: Vec<u8>,
    ) {
        let _serial = inner
            .conv_write_serial
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.committed_seq(&scope)
                .is_some_and(|committed| seq < committed)
            {
                return;
            }
            if let Some((_, pending_gen, pending_seq, _)) = q.baselines.get(&scope) {
                if *pending_gen > conv_gen || (*pending_gen == conv_gen && *pending_seq > seq) {
                    return;
                }
                q.baselines.remove(&scope);
            }
        }
        if !inner.cache_writes_enabled.load(Ordering::Acquire) {
            return;
        }
        if inner
            .conversation_cache
            .write(
                conv_gen,
                CacheWriteClass::Optional,
                CacheWriteOp::ReplaceBaseline {
                    scope: scope.clone(),
                    seq,
                    payload,
                },
            )
            .is_ok()
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.record_committed_seq(&scope, seq);
        }
    }

    pub(crate) fn enqueue_flush_dirty_cards(&self, inner_weak: &Weak<MegazordInner>) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if q.shutdown {
                return;
            }
            q.flush_dirty_cards = true;
            self.shared.work_cv.notify_one();
        }
        self.ensure_started(inner_weak);
    }

    /// Non-blockingly discard queued optional baselines and dirty card signals before signaling pools.
    pub(crate) fn clear_queued(&self) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.baselines.clear();
        q.flush_dirty_cards = false;
    }

    /// Wait until any in-flight DB worker op finishes, bounded by a shared absolute `deadline`.
    pub(crate) fn wait_idle_until(&self, deadline: Instant) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        while q.in_flight {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (next_q, wait_res) = self
                .shared
                .idle_cv
                .wait_timeout(q, remaining)
                .unwrap_or_else(|e| e.into_inner());
            q = next_q;
            if wait_res.timed_out() {
                break;
            }
        }
    }

    pub(crate) fn shutdown(&self) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.shutdown = true;
            q.baselines.clear();
            q.flush_dirty_cards = false;
            self.shared.work_cv.notify_all();
        }
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle
            && h.thread().id() != std::thread::current().id()
        {
            let _ = h.join();
        }
    }
}

fn db_persist_worker_loop(shared: Arc<DbPersistShared>, inner_weak: Weak<MegazordInner>) {
    loop {
        let next_job = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.shutdown {
                    return;
                }
                if q.flush_dirty_cards {
                    q.flush_dirty_cards = false;
                    q.in_flight = true;
                    break Some(None);
                }
                if let Some(oldest_scope) = q
                    .baselines
                    .iter()
                    .min_by_key(|(_, (t, _, _, _))| *t)
                    .map(|(k, _)| k.clone())
                    && let Some((_, submitted_gen, seq, payload)) =
                        q.baselines.remove(&oldest_scope)
                {
                    q.in_flight = true;
                    break Some(Some((oldest_scope, submitted_gen, seq, payload)));
                }
                q = shared.work_cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        let Some(inner) = inner_weak.upgrade() else {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.in_flight = false;
            shared.idle_cv.notify_all();
            return;
        };

        let _ = catch_unwind(AssertUnwindSafe(|| {
            if !inner.cache_writes_enabled.load(Ordering::Acquire) {
                return;
            }
            match next_job {
                Some(None) => {
                    let _ = inner.flush_dirty_shell_cards_sync();
                }
                Some(Some((scope, submitted_gen, seq, payload))) => {
                    let _serial = inner
                        .conv_write_serial
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let stale = {
                        let q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                        q.committed_seq(&scope)
                            .is_some_and(|committed| seq < committed)
                    };
                    if stale
                        || !inner.cache_writes_enabled.load(Ordering::Acquire)
                        || inner.conversation_cache.generation() != submitted_gen
                    {
                        return;
                    }
                    if inner
                        .conversation_cache
                        .write(
                            submitted_gen,
                            CacheWriteClass::Optional,
                            CacheWriteOp::ReplaceBaseline {
                                scope: scope.clone(),
                                seq,
                                payload,
                            },
                        )
                        .is_ok()
                    {
                        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                        q.record_committed_seq(&scope, seq);
                    }
                }
                None => {}
            }
        }));

        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.in_flight = false;
        shared.idle_cv.notify_all();
    }
}

pub(crate) struct MegazordInner {
    /// Lightweight Level 1 lock serializing non-blocking dual-SQLite lifecycle flag/generation
    /// transitions. NEVER held across blocking SQLite drains, Pen shutdown, or foreign callbacks.
    pub(crate) lifecycle: Mutex<()>,
    /// Monotonic epoch incremented on every lifecycle transition so stale post-drain stages and
    /// reports can never clobber a newer `resume_writes` or return a false `safe_to_suspend`.
    pub(crate) lifecycle_epoch: AtomicU64,
    /// Latched once `shutdown_internal` begins so re-entrant `resume_writes` / `will_resign_active`
    /// cannot resurrect supervisor/failback state after terminal shutdown started.
    pub(crate) shutdown_started: AtomicBool,
    /// Set only after both SQLite pools finish closing in `shutdown_internal`.
    pub(crate) shutdown_complete: AtomicBool,
    /// Serializes sync and offloaded conversation baseline writes so stale offloaded sequences
    /// can never overwrite a newer synchronous write for the same scope.
    pub(crate) conv_write_serial: Mutex<()>,
    pub(crate) self_weak: Weak<MegazordInner>,
    pub(crate) db_worker: DbPersistWorker,
    pub(crate) pen: Arc<PenTransportManager>,
    pub(crate) supervisor: Arc<SupervisorHandle>,
    pub(crate) rpc: Arc<HostRpcClientHandle>,
    pub(crate) engine: Arc<ClientCoreEngine>,
    pub(crate) workspace: Arc<WorkspaceHandle>,
    pub(crate) thread_session: Arc<ThreadSessionHandle>,
    pub(crate) composer_outbox: Arc<ComposerOutboxHandle>,
    pub(crate) conversation_cache: Arc<ConversationCache>,
    pub(crate) shell_cache: Arc<CacheShellHandle>,
    pub(crate) diff_read: Arc<DiffReadStoreHandle>,
    pub(crate) files: Arc<FilesStoreHandle>,
    pub(crate) terminal: Arc<TerminalStoreHandle>,
    pub(crate) prs: Arc<PrStoreHandle>,
    pub(crate) git_write: Arc<GitWriteStoreHandle>,
    pub(crate) notes: Arc<NotesStoreHandle>,
    pub(crate) memory: Arc<MemoryStoreHandle>,
    pub(crate) media_studio: Arc<MediaStudioStoreHandle>,
    pub(crate) live_view: Arc<LiveViewStoreHandle>,
    pub(crate) deep_links: Arc<DeepLinkRouterHandle>,
    pub(crate) preferences: Arc<PreferencesStoreHandle>,
    pub(crate) diagnostics: Arc<DiagnosticsCollectorHandle>,
    pub(crate) notifications: Arc<NotificationCoordinatorHandle>,
    pub(crate) runtime: Mutex<RuntimeState>,
    pub(crate) active_markdown: Mutex<Option<ActiveMarkdownSlot>>,
    pub(crate) metrics: AtomicBoundaryMetrics,
    pub(crate) listener_failures: AtomicU64,
    pub(crate) cache_writes_enabled: AtomicBool,
}

impl Drop for MegazordInner {
    fn drop(&mut self) {
        self.cache_writes_enabled.store(false, Ordering::SeqCst);
        self.db_worker.shutdown();
        // Extract any remaining foreign listener before dropping unlocked inside `catch_unwind`
        // so a panicking foreign destructor can never unwind across Rust drop paths.
        let listener = self
            .runtime
            .get_mut()
            .ok()
            .and_then(|state| state.listener.take().map(|(_, cb)| cb));
        if let Some(cb) = listener {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(cb)));
        }
    }
}

impl MegazordInner {
    pub(crate) fn new(config: FfiNativeClientConfig) -> Result<Arc<Self>, FfiNativeClientError> {
        let engine = ClientCoreEngine::new(config.engine).map_err(|e| {
            FfiNativeClientError::InvalidConfig {
                reason: e.to_string(),
            }
        })?;
        let conversation_cache = ConversationCache::new(
            config.conversations_db_path.clone(),
            config.conversation_cache,
        )
        .map_err(|e| FfiNativeClientError::InvalidConfig {
            reason: e.to_string(),
        })?;
        let shell_cache = match config.shell_store_path {
            Some(path) => CacheShellHandle::new(path, config.shell_cache),
            None => CacheShellHandle::from_conversations_path(
                config.conversations_db_path,
                config.shell_cache,
            ),
        }
        .map_err(|e| FfiNativeClientError::InvalidConfig {
            reason: e.to_string(),
        })?;
        let pen = PenTransportManager::new(config.pen_transport).map_err(|e| {
            FfiNativeClientError::InvalidConfig {
                reason: e.to_string(),
            }
        })?;

        Ok(Arc::new_cyclic(|weak| Self {
            lifecycle: Mutex::new(()),
            lifecycle_epoch: AtomicU64::new(0),
            shutdown_started: AtomicBool::new(false),
            shutdown_complete: AtomicBool::new(false),
            conv_write_serial: Mutex::new(()),
            self_weak: Weak::clone(weak),
            db_worker: DbPersistWorker::new(),
            pen,
            supervisor: SupervisorHandle::new(),
            rpc: HostRpcClientHandle::new(),
            engine,
            workspace: WorkspaceHandle::new(),
            thread_session: ThreadSessionHandle::new(),
            composer_outbox: ComposerOutboxHandle::new(),
            conversation_cache,
            shell_cache,
            diff_read: DiffReadStoreHandle::new(default_diff_parse_config()),
            files: FilesStoreHandle::new(256 * 1024, 500),
            terminal: TerminalStoreHandle::new(50),
            prs: PrStoreHandle::new(),
            git_write: GitWriteStoreHandle::new("default".into(), ".".into()),
            notes: NotesStoreHandle::new("default".into()),
            memory: MemoryStoreHandle::new("default".into()),
            media_studio: MediaStudioStoreHandle::new("default".into()),
            live_view: LiveViewStoreHandle::new("default".into()),
            deep_links: DeepLinkRouterHandle::new(),
            preferences: PreferencesStoreHandle::new(),
            diagnostics: DiagnosticsCollectorHandle::new(),
            notifications: NotificationCoordinatorHandle::new(),
            runtime: Mutex::new(RuntimeState::new()),
            active_markdown: Mutex::new(None),
            metrics: AtomicBoundaryMetrics::default(),
            listener_failures: AtomicU64::new(0),
            cache_writes_enabled: AtomicBool::new(true),
        }))
    }

    pub(crate) fn lock_runtime(
        &self,
    ) -> Result<MutexGuard<'_, RuntimeState>, FfiNativeClientError> {
        self.runtime
            .lock()
            .map_err(|_| FfiNativeClientError::Poisoned)
    }

    fn drop_listener_safely(&self, listener: Arc<dyn NativeClientWakeListener>) {
        if catch_unwind(AssertUnwindSafe(move || drop(listener))).is_err() {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn deliver_wake(&self, pending: PendingWake) -> Result<(), FfiNativeClientError> {
        let PendingWake {
            listener,
            signal,
            generation,
        } = pending;
        self.metrics.inc_wake_signal();
        let delivered = matches!(
            catch_unwind(AssertUnwindSafe(|| {
                listener.on_native_changes_available(signal)
            })),
            Ok(Ok(()))
        );
        self.drop_listener_safely(listener);
        if !delivered {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            self.lock_runtime()?.rearm_if_generation(generation);
        }
        Ok(())
    }

    pub(crate) fn subscribe_wake_internal(
        &self,
        listener: Arc<dyn NativeClientWakeListener>,
    ) -> Result<u64, FfiNativeClientError> {
        let result = {
            let mut guard = self.lock_runtime()?;
            if guard.listener.is_some() {
                Err(listener)
            } else {
                guard.next_listener_id = guard.next_listener_id.saturating_add(1);
                let id = guard.next_listener_id;
                guard.listener = Some((id, listener));
                guard.wake_armed = true;
                guard.wake_generation = guard.wake_generation.saturating_add(1);
                let wake = guard.take_wake();
                Ok((id, wake))
            }
        };
        match result {
            Err(rejected) => {
                self.drop_listener_safely(rejected);
                Err(FfiNativeClientError::ListenerAlreadySubscribed)
            }
            Ok((id, wake)) => {
                if let Some(pending) = wake {
                    self.deliver_wake(pending)?;
                }
                Ok(id)
            }
        }
    }

    pub(crate) fn unsubscribe_wake_internal(
        &self,
        subscription_id: u64,
    ) -> Result<bool, FfiNativeClientError> {
        let dropped = {
            let mut guard = self.lock_runtime()?;
            if guard
                .listener
                .as_ref()
                .is_some_and(|(id, _)| *id == subscription_id)
            {
                let prev = guard.listener.take().map(|(_, cb)| cb);
                guard.wake_armed = true;
                guard.wake_generation = guard.wake_generation.saturating_add(1);
                prev
            } else {
                None
            }
        };
        let removed = dropped.is_some();
        if let Some(listener) = dropped {
            self.drop_listener_safely(listener);
        }
        Ok(removed)
    }

    pub(crate) fn set_active_surface_internal(
        &self,
        surface: FfiClientSurface,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        let prev_key = {
            let guard = self.lock_runtime()?;
            surface_to_thread_key_core(guard.runtime.active_surface())
        };
        let active_key = surface_to_thread_key_ffi(&surface);

        // When leaving a previously visible thread, close its coalescer session and clear buffered
        // metadata so stale deltas can never mix on revisit or exhaust the 128-session cap.
        if let Some((prev_env, prev_thr)) = prev_key
            && active_key
                .as_ref()
                .is_none_or(|k| k.environment_id != prev_env || k.thread_id != prev_thr)
        {
            let _ = self
                .thread_session
                .close_thread_session(prev_env.clone(), prev_thr.clone());
            let mut guard = self.lock_runtime()?;
            guard.buffered_visible_meta.remove(&(prev_env, prev_thr));
        }

        let _ = self.supervisor.set_client_surface(surface.clone(), now_ms);
        let _ = self.thread_session.set_active_surface(surface.clone());
        let _ = self.workspace.set_active_thread(active_key.clone());
        let _ = self
            .workspace
            .set_foreground(!matches!(surface, FfiClientSurface::Background));

        {
            let mut guard = self.lock_runtime()?;
            guard.runtime.set_active_surface(surface.into());
        }

        let mut md = self
            .active_markdown
            .lock()
            .map_err(|_| FfiNativeClientError::Poisoned)?;
        match active_key {
            Some(key) => {
                let same = md.as_ref().is_some_and(|slot| {
                    slot.environment_id == key.environment_id && slot.thread_id == key.thread_id
                });
                if !same {
                    *md = Some(ActiveMarkdownSlot {
                        environment_id: key.environment_id,
                        thread_id: key.thread_id,
                        item_id: None,
                        session: StreamingMarkdownSession::new(),
                    });
                }
            }
            None => *md = None,
        }
        Ok(())
    }

    pub(crate) fn set_runtime_foreground(
        &self,
        foreground: bool,
    ) -> Result<(), FfiNativeClientError> {
        let mut guard = self.lock_runtime()?;
        guard.runtime.set_foreground(foreground);
        Ok(())
    }

    pub(crate) fn current_surface_ffi(&self) -> Result<FfiClientSurface, FfiNativeClientError> {
        let guard = self.lock_runtime()?;
        Ok(match guard.runtime.active_surface() {
            goat2_client_core::ClientSurface::Workspace => FfiClientSurface::Workspace,
            goat2_client_core::ClientSurface::Thread {
                environment_id,
                thread_id,
            } => FfiClientSurface::Thread {
                environment_id: environment_id.clone(),
                thread_id: thread_id.clone(),
            },
            goat2_client_core::ClientSurface::Bot {
                environment_id,
                bot_id,
            } => FfiClientSurface::Bot {
                environment_id: environment_id.clone(),
                bot_id: bot_id.clone(),
            },
            goat2_client_core::ClientSurface::Terminal {
                environment_id,
                thread_id,
                session_id,
            } => FfiClientSurface::Terminal {
                environment_id: environment_id.clone(),
                thread_id: thread_id.clone(),
                session_id: session_id.clone(),
            },
            goat2_client_core::ClientSurface::Review {
                environment_id,
                thread_id,
            } => FfiClientSurface::Review {
                environment_id: environment_id.clone(),
                thread_id: thread_id.clone(),
            },
            goat2_client_core::ClientSurface::Background => FfiClientSurface::Background,
        })
    }

    pub(crate) fn attach_socket_internal(
        &self,
        environment_id: &str,
        socket_id: &str,
        now_ms: u64,
    ) -> Result<FfiRpcAttachOutcome, FfiNativeClientError> {
        let _ = self.supervisor.on_socket_connected(
            environment_id.to_owned(),
            socket_id.to_owned(),
            None,
            now_ms,
        );
        let outcome = self
            .rpc
            .attach_socket(environment_id.to_owned(), socket_id.to_owned())
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "rpc".into(),
                reason: e.to_string(),
            })?;
        let _ = self.composer_outbox.on_socket_reconnected(
            environment_id.to_owned(),
            outcome.attachment_epoch,
            now_ms,
        );
        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.runtime.push_socket_state(
                environment_id.to_owned(),
                socket_id.to_owned(),
                true,
                outcome.attachment_epoch,
                None,
            );
            guard.take_wake()
        };
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }
        Ok(outcome)
    }

    pub(crate) fn on_socket_closed_internal(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        close_code: Option<u16>,
        reason: String,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        let _ = self.supervisor.on_socket_closed(
            environment_id.to_owned(),
            socket_id.to_owned(),
            close_code,
            reason,
            now_ms,
        );
        if attachment_epoch > 0
            && let Ok(report) = self.rpc.on_socket_closed(
                environment_id.to_owned(),
                socket_id.to_owned(),
                attachment_epoch,
                close_code,
            )
            && !report.was_active
        {
            // Already torn down on this epoch (e.g. closed synchronously by command pump);
            // skip duplicate SocketStateChanged notification.
            return Ok(());
        }
        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.runtime.push_socket_state(
                environment_id.to_owned(),
                socket_id.to_owned(),
                false,
                attachment_epoch,
                close_code,
            );
            guard.take_wake()
        };
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }
        Ok(())
    }

    pub(crate) fn active_markdown_snapshot_internal(
        &self,
    ) -> Result<Option<FfiMarkdownSnapshot>, FfiNativeClientError> {
        let session = {
            let md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            md.as_ref().map(|slot| Arc::clone(&slot.session))
        };
        match session {
            Some(s) => s
                .snapshot()
                .map(Some)
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "markdown".into(),
                    reason: e.to_string(),
                }),
            None => Ok(None),
        }
    }

    pub(crate) fn trim_active_markdown(
        &self,
        keep_active_surface: bool,
    ) -> Result<u32, FfiNativeClientError> {
        if keep_active_surface {
            return Ok(0);
        }
        let mut md = self
            .active_markdown
            .lock()
            .map_err(|_| FfiNativeClientError::Poisoned)?;
        Ok(u32::from(md.take().is_some()))
    }

    pub(crate) fn shrink_runtime(&self) -> Result<(), FfiNativeClientError> {
        let mut guard = self.lock_runtime()?;
        guard.runtime.shrink_to_fit();
        guard.known_shell_cards.clear();
        guard.deferred_supervisor_commands.shrink_to_fit();
        Ok(())
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;

    fn dummy_card(env: &str, thr: &str) -> FfiShellCard {
        FfiShellCard {
            environment_id: env.into(),
            thread_id: thr.into(),
            kind: "thread".into(),
            title: "t".into(),
            subtitle: String::new(),
            project_id: "default".into(),
            status: "ready".into(),
            owned: true,
            unread_count: 0,
            sort_ts_ms: 1,
            json_blob: "{}".into(),
        }
    }

    #[test]
    fn runtime_state_maps_enforce_hard_caps() {
        let mut st = RuntimeState::new();
        for i in 0..(MAX_KNOWN_SHELL_CARDS + 100) {
            st.insert_known_shell_card(("e".into(), format!("k-{i}")), false, false);
        }
        assert_eq!(st.known_shell_cards.len(), MAX_KNOWN_SHELL_CARDS);

        for i in 0..(MAX_DIRTY_SHELL_CARDS + 100) {
            let tid = format!("d-{i}");
            st.insert_dirty_shell_card(("e".into(), tid.clone()), dummy_card("e", &tid));
        }
        assert_eq!(st.dirty_shell_cards.len(), MAX_DIRTY_SHELL_CARDS);

        for i in 0..(MAX_BUFFERED_VISIBLE_META + 50) {
            st.upsert_buffered_visible_meta(
                ("e".into(), format!("b-{i}")),
                "item".into(),
                0,
                false,
            );
        }
        assert_eq!(st.buffered_visible_meta.len(), MAX_BUFFERED_VISIBLE_META);
    }
}
