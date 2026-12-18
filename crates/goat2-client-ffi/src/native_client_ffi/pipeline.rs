//! Internal Megazord coordinator (`MegazordInner`) state, wake delivery, surface focus & sockets.
//!
//! Enforces strict non-nested lock ordering: no two subsystem mutexes are ever held at the same
//! time, and foreign [`NativeClientWakeListener`] callbacks and drops execute unlocked inside
//! `catch_unwind`.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::pipeline::NativeClientRuntime;

use crate::cache::ConversationCache;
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
use crate::supervisor_ffi::SupervisorHandle;
use crate::thread_session_ffi::{FfiClientSurface, ThreadSessionHandle};
use crate::workspace_ffi::WorkspaceHandle;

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
    pub(crate) dirty_shell_cards: BTreeMap<(String, String), FfiShellCard>,
    pub(crate) known_shell_cards: BTreeMap<(String, String), (bool, bool)>,
    pub(crate) buffered_visible_meta: BTreeMap<(String, String), BufferedVisibleMeta>,
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            runtime: NativeClientRuntime::new(),
            next_listener_id: 0,
            listener: None,
            wake_armed: true,
            wake_generation: 0,
            dirty_shell_cards: BTreeMap::new(),
            known_shell_cards: BTreeMap::new(),
            buffered_visible_meta: BTreeMap::new(),
        }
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

pub(crate) struct MegazordInner {
    /// Level 1 lock serializing dual-SQLite lifecycle transitions (`will_resign_active`,
    /// `quiesce_and_close`, `background_time_expiring`, `resume_writes`, `shutdown`). Never
    /// acquired by `ingest_raw_frame_internal` or held across foreign callbacks.
    pub(crate) lifecycle: Mutex<()>,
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

        Ok(Arc::new(Self {
            lifecycle: Mutex::new(()),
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
        Ok(())
    }
}
