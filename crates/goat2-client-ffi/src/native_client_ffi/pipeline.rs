//! Internal Megazord coordinator (`MegazordInner`) state, wake delivery, surface focus & sockets.
//!
//! Enforces strict non-nested lock ordering: no two subsystem mutexes are ever held at the same
//! time, and foreign [`NativeClientWakeListener`] callbacks and drops execute unlocked inside
//! `catch_unwind`.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};

use goat2_client_core::pipeline::NativeClientRuntime;

use crate::cache::ConversationCache;
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCard};
use crate::composer_outbox_ffi::ComposerOutboxHandle;
use crate::core_platform_ffi::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, PreferencesStoreHandle,
};
use crate::domains_mvp_ffi::{
    DiffReadStoreHandle, FilesStoreHandle, PrStoreHandle, TerminalStoreHandle,
};
use crate::domains_parity_ffi::{
    GitWriteStoreHandle, LiveViewStoreHandle, MediaStudioStoreHandle, MemoryStoreHandle,
    NotesStoreHandle,
};
use crate::engine::ClientCoreEngine;
use crate::markdown_ffi::StreamingMarkdownSession;
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_transport_ffi::PenTransportManager;
use crate::rpc_ffi::HostRpcClientHandle;
use crate::supervisor_ffi::{FfiSupervisorCommand, SupervisorHandle};
use crate::thread_session_ffi::ThreadSessionHandle;
use crate::workspace_ffi::WorkspaceHandle;

pub(crate) const MAX_DIRTY_SHELL_CARDS: usize = 2_048;
pub(crate) const MAX_KNOWN_SHELL_CARDS: usize = 4_096;
pub(crate) const MAX_BUFFERED_VISIBLE_META: usize = 256;
pub(crate) const MAX_ACTIVE_MARKDOWN_SLOTS: usize = 64;
const MAX_DEFERRED_SUPERVISOR_COMMANDS: usize = 64;
const MAX_PENDING_DB_BASELINES: usize = 128;
const MAX_TRACKED_BASELINE_SCOPES: usize = 512;

use super::metrics::AtomicBoundaryMetrics;
use super::types::{FfiNativeWakeSignal, NativeClientWakeListener};

mod db_persist;
mod inner;

#[cfg(test)]
mod bounds_tests;

pub(crate) struct PendingWake {
    listener: Arc<dyn NativeClientWakeListener>,
    signal: FfiNativeWakeSignal,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BufferedVisibleMeta {
    pub(crate) item_id: String,
    pub(crate) first_offset_utf16: u64,
    pub(crate) stream_kind: Option<String>,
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
        stream_kind: Option<String>,
        is_final: bool,
    ) {
        let touch = self.next_touch();
        if let Some((entry_touch, meta)) = self.buffered_visible_meta.get_mut(&key) {
            *entry_touch = touch;
            meta.is_final |= is_final;
            if meta.stream_kind.is_none() {
                meta.stream_kind = stream_kind;
            }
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
                    stream_kind,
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
    pub(crate) item_id: Option<String>,
    pub(crate) next_offset_utf16: u64,
    pub(crate) session: Arc<StreamingMarkdownSession>,
}

/// Bounded per-`(environment_id, thread_id)` active streaming Markdown table preventing any
/// cross-environment or cross-thread bleed.
#[derive(Default)]
pub(crate) struct ActiveMarkdownMap {
    touch_seq: u64,
    slots: BTreeMap<(String, String), (u64, ActiveMarkdownSlot)>,
}

impl ActiveMarkdownMap {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn next_touch(&mut self) -> u64 {
        self.touch_seq = self.touch_seq.wrapping_add(1);
        self.touch_seq
    }

    pub(crate) fn get(&self, key: &(String, String)) -> Option<&ActiveMarkdownSlot> {
        self.slots.get(key).map(|(_, slot)| slot)
    }

    pub(crate) fn remove(&mut self, key: &(String, String)) -> Option<ActiveMarkdownSlot> {
        self.slots.remove(key).map(|(_, slot)| slot)
    }

    pub(crate) fn remove_if(
        &mut self,
        key: &(String, String),
        predicate: impl FnOnce(&ActiveMarkdownSlot) -> bool,
    ) -> Option<ActiveMarkdownSlot> {
        if self.slots.get(key).is_some_and(|(_, slot)| predicate(slot)) {
            self.slots.remove(key).map(|(_, slot)| slot)
        } else {
            None
        }
    }

    pub(crate) fn remove_environment(&mut self, environment_id: &str) -> Vec<ActiveMarkdownSlot> {
        let keys: Vec<(String, String)> = self
            .slots
            .keys()
            .filter(|(env, _)| env == environment_id)
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, slot)) = self.slots.remove(&key) {
                removed.push(slot);
            }
        }
        removed
    }

    pub(crate) fn clear_all(&mut self) -> Vec<ActiveMarkdownSlot> {
        std::mem::take(&mut self.slots)
            .into_values()
            .map(|(_, slot)| slot)
            .collect()
    }

    pub(crate) fn retain_only(
        &mut self,
        keep_key: Option<&(String, String)>,
    ) -> Vec<ActiveMarkdownSlot> {
        let keys: Vec<(String, String)> = self
            .slots
            .keys()
            .filter(|k| keep_key != Some(*k))
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, slot)) = self.slots.remove(&key) {
                removed.push(slot);
            }
        }
        removed
    }

    /// Retrieve or create the slot for `(environment_id, thread_id)` matching `item_id` (resetting
    /// the slot when `item_id` changes) and advance `next_offset_utf16`.
    pub(crate) fn upsert_for_chunk(
        &mut self,
        key: (String, String),
        item_id: &str,
        next_offset_utf16: u64,
    ) -> Arc<StreamingMarkdownSession> {
        let touch = self.next_touch();
        let same_item = self.slots.get(&key).is_some_and(|(_, slot)| {
            slot.item_id
                .as_deref()
                .is_none_or(|existing| existing == item_id)
        });
        if same_item && let Some((entry_touch, slot)) = self.slots.get_mut(&key) {
            *entry_touch = touch;
            if slot.item_id.is_none() {
                slot.item_id = Some(item_id.to_owned());
            }
            slot.next_offset_utf16 = next_offset_utf16;
            return Arc::clone(&slot.session);
        }

        if !self.slots.contains_key(&key)
            && self.slots.len() >= MAX_ACTIVE_MARKDOWN_SLOTS
            && let Some(oldest) = self
                .slots
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
        {
            self.slots.remove(&oldest);
        }

        let session = StreamingMarkdownSession::new();
        let cloned = Arc::clone(&session);
        self.slots.insert(
            key,
            (
                touch,
                ActiveMarkdownSlot {
                    item_id: Some(item_id.to_owned()),
                    next_offset_utf16,
                    session,
                },
            ),
        );
        cloned
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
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
    pub(crate) active_markdown: Mutex<ActiveMarkdownMap>,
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
