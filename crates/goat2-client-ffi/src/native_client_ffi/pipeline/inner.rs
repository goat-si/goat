//! [`super::MegazordInner`] construction, wake delivery and listener subscription, surface focus,
//! socket attach and close, and the active markdown slot.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use goat2_client_cache::SiblingStoreLayout;
use goat2_mobile_transport::frame::MAX_WIRE_PAYLOAD_BYTES;

use crate::cache::ConversationCache;
use crate::cache_shell_ffi::CacheShellHandle;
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
use crate::error::redact_error_message;
use crate::indexes::CardIndexes;
use crate::markdown_ffi::FfiMarkdownSnapshot;
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_http_media_ffi::set_shared_direct_hint_cache;
use crate::pen_transport_ffi::{
    PenTransportError, PenTransportManager, pen_direct_hint_cache_open,
};
use crate::rpc_ffi::{FfiRpcAttachOutcome, HostRpcClientHandle};
use crate::supervisor_ffi::SupervisorHandle;
use crate::thread_session_ffi::{FfiClientSurface, ThreadSessionHandle};
use crate::workspace_ffi::WorkspaceHandle;

use super::super::convert::{surface_to_thread_key_core, surface_to_thread_key_ffi};
use super::super::metrics::AtomicBoundaryMetrics;
use super::super::types::{
    FfiManagedSocketInfo, FfiNativeClientConfig, FfiNativeClientError, NativeClientWakeListener,
};
use super::{ActiveMarkdownMap, MegazordInner, PendingWake, RuntimeState};

fn is_gsb1_control_eligible(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_WIRE_PAYLOAD_BYTES {
        return false;
    }
    // Never tunnel transport negotiation handshakes inside GSB1; fast-path skip JSON parsing
    // unless the payload mentions `transport_negotiate` or contains `\u` JSON Unicode escapes
    // (preventing `\u005f` bypasses). Fail closed to UTF-8 text if the JSON envelope cannot parse.
    if text.contains("transport_negotiate") || text.contains("\\u") {
        let peek = super::super::ingest::parser::peek_frame_envelope(text);
        match peek.envelope.as_ref() {
            None => return false,
            Some(env)
                if matches!(
                    env.kind_str().as_ref(),
                    "transport_negotiate" | "transport_negotiated"
                ) =>
            {
                return false;
            }
            Some(_) => {}
        }
    }
    true
}

fn resolve_direct_hints_path(
    top_level: Option<&str>,
    pen_transport: Option<&str>,
) -> Result<Option<String>, FfiNativeClientError> {
    if let Some(path) = top_level
        && path.trim().is_empty()
    {
        return Err(FfiNativeClientError::InvalidConfig {
            reason: "direct_hints_path must not be empty".into(),
        });
    }
    if let Some(path) = pen_transport
        && path.trim().is_empty()
    {
        return Err(FfiNativeClientError::InvalidConfig {
            reason: "pen_transport.direct_hints_path must not be empty".into(),
        });
    }
    match (top_level, pen_transport) {
        (Some(top), Some(pen)) if top != pen => Err(FfiNativeClientError::InvalidConfig {
            reason: "conflicting direct_hints_path in FfiNativeClientConfig and PenTransportConfig"
                .into(),
        }),
        (Some(path), _) | (None, Some(path)) => Ok(Some(path.to_owned())),
        (None, None) => Ok(None),
    }
}

impl MegazordInner {
    pub(crate) fn new(config: FfiNativeClientConfig) -> Result<Arc<Self>, FfiNativeClientError> {
        // Validate transport config and direct hint path BEFORE opening SQLite stores or latching
        // the process-wide direct hint owner so invalid configs never leave partial state behind.
        config
            .pen_transport
            .validate()
            .map_err(|e| FfiNativeClientError::InvalidConfig {
                reason: redact_error_message(&e.to_string()),
            })?;
        let direct_hints_path = resolve_direct_hints_path(
            config.direct_hints_path.as_deref(),
            config.pen_transport.direct_hints_path.as_deref(),
        )?;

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
        let composer_outbox = ComposerOutboxHandle::from_conversations_path(
            &config.conversations_db_path,
        )
        .map_err(|e| FfiNativeClientError::InvalidConfig {
            reason: e.to_string(),
        })?;
        let conv_db_path = PathBuf::from(&config.conversations_db_path);
        let resolved_shell_store_path = match &config.shell_store_path {
            Some(path) => PathBuf::from(path),
            None => SiblingStoreLayout::from_conversations_path(&config.conversations_db_path)
                .map_err(|e| FfiNativeClientError::InvalidConfig {
                    reason: e.to_string(),
                })?
                .shell_store_path()
                .to_path_buf(),
        };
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
        let pen = match direct_hints_path {
            Some(path) => {
                let channel = config.pen_transport.channel;
                let cache = pen_direct_hint_cache_open(path, channel).map_err(|e| {
                    FfiNativeClientError::InvalidConfig {
                        reason: redact_error_message(&e.to_string()),
                    }
                })?;
                let mgr = PenTransportManager::new_with_direct_hint_cache(
                    config.pen_transport,
                    Arc::clone(&cache),
                )
                .map_err(|e| FfiNativeClientError::InvalidConfig {
                    reason: redact_error_message(&e.to_string()),
                })?;
                set_shared_direct_hint_cache(channel, cache);
                mgr
            }
            None => PenTransportManager::new(config.pen_transport).map_err(|e| {
                FfiNativeClientError::InvalidConfig {
                    reason: redact_error_message(&e.to_string()),
                }
            })?,
        };

        let default_include_schema_binary = config.include_schema_binary;
        let mut runtime = RuntimeState::new();
        runtime
            .runtime
            .set_keeps_saved_cards_on_reset(config.keep_saved_cards_on_reset);
        let shell_store_path_for_inner = resolved_shell_store_path.clone();

        let inner = Arc::new_cyclic(move |weak| Self {
            lifecycle: Mutex::new(()),
            lifecycle_epoch: AtomicU64::new(0),
            shutdown_started: AtomicBool::new(false),
            shutdown_complete: AtomicBool::new(false),
            self_weak: Weak::clone(weak),
            default_include_schema_binary,
            shell_store_path: shell_store_path_for_inner,
            pen,
            supervisor: SupervisorHandle::new(),
            rpc: HostRpcClientHandle::new(),
            engine,
            card_indexes: CardIndexes::new(None),
            workspace: WorkspaceHandle::new(),
            thread_session: ThreadSessionHandle::new(),
            composer_outbox,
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
            runtime: Mutex::new(runtime),
            active_markdown: Mutex::new(ActiveMarkdownMap::new()),
            stream_epoch_counter: AtomicU64::new(0),
            metrics: AtomicBoundaryMetrics::default(),
            listener_failures: AtomicU64::new(0),
            cache_writes_enabled: AtomicBool::new(true),
            v2_migration_sealed: AtomicBool::new(false),
        });

        inner.cold_start_migrate_and_hydrate(&conv_db_path, &resolved_shell_store_path);
        Ok(inner)
    }

    pub(crate) fn next_stream_epoch(&self) -> u64 {
        self.stream_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1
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

        // When leaving a previously visible thread (or moving to Workspace/Background), allocate a
        // fresh stream fence epoch and fence runtime, coalescer, and active_markdown so any
        // in-flight `flush_coalesced` or racing delta cannot resurrect a stale slot.
        let departed_key = prev_key.filter(|(prev_env, prev_thr)| {
            active_key
                .as_ref()
                .is_none_or(|k| k.environment_id != *prev_env || k.thread_id != *prev_thr)
        });
        let fence_epoch = if active_key.is_none() || departed_key.is_some() {
            Some(self.next_stream_epoch())
        } else {
            None
        };

        let _ = self.supervisor.set_client_surface(surface.clone(), now_ms);
        let _ = self.thread_session.set_active_surface(surface.clone());
        let _ = self.workspace.set_active_thread(active_key.clone());
        let _ = self
            .workspace
            .set_foreground(!matches!(surface, FfiClientSurface::Background));

        {
            let mut guard = self.lock_runtime()?;
            if let Some(fence) = fence_epoch {
                if active_key.is_none() {
                    guard.advance_global_epoch(fence);
                } else if let Some(ref prev) = departed_key {
                    guard.advance_stream_epoch(prev.clone(), fence);
                }
            }
            guard.runtime.set_active_surface(surface.into());
        }
        self.report_turns();

        if let Some(fence) = fence_epoch {
            if active_key.is_none() {
                let _ = self.thread_session.fence_global_epoch(fence);
            } else if let Some((ref prev_env, ref prev_thr)) = departed_key {
                let _ = self
                    .thread_session
                    .fence_session_epoch(prev_env, prev_thr, fence, true);
            }
        }

        let finished_slots = if let Some(fence) = fence_epoch {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            match (active_key, departed_key) {
                (None, _) => md.fence_all(fence),
                (Some(_), Some(prev)) => md.fence_key(&prev, fence).into_iter().collect(),
                (Some(_), None) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        for slot in finished_slots {
            let _ = slot.session.append_and_maybe_finish("", true);
        }
        Ok(())
    }

    pub(crate) fn set_runtime_foreground(
        &self,
        foreground: bool,
    ) -> Result<(), FfiNativeClientError> {
        self.lock_runtime()?.runtime.set_foreground(foreground);
        self.report_turns();
        Ok(())
    }

    /// Tells every open socket whether it carries the turn on the screen: its direct link is watched closely then.
    pub(crate) fn report_turns(&self) {
        let Ok(snapshot) = self.rpc.snapshot() else {
            return;
        };
        let Ok(guard) = self.lock_runtime() else {
            return;
        };
        // Held to the end: what a frame or another change of the screen says must come before or after all of this.
        let machine = guard.runtime.visible_turn_machine().map(str::to_owned);
        let sockets = snapshot.attached_sockets;
        // The thread of a machine without a socket of its own comes over a hub, and any of them can be the one.
        let is_relayed = machine
            .as_ref()
            .is_some_and(|m| sockets.iter().all(|s| s.environment_id != *m));
        for socket in sockets {
            let runs = is_relayed || machine.as_ref() == Some(&socket.environment_id);
            // A socket that just closed has no link to tell.
            let _ = self.pen.set_socket_turn(&socket.socket_id, runs);
        }
    }

    /// A frame of a running turn came over this socket. The person may have left the thread while it was on its way. Then
    /// [Self::report_turns] has said what holds now, and the socket may already carry the turn of the next thread.
    pub(crate) fn report_running_frame(
        &self,
        socket_id: &str,
        environment_id: &str,
        thread_id: &str,
    ) -> Result<(), FfiNativeClientError> {
        let guard = self.lock_runtime()?;
        if guard.runtime.is_visible_turn(environment_id, thread_id) {
            let _ = self.pen.set_socket_turn(socket_id, true);
        }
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

    /// Sends in flight on the older socket go again. One that was still attached costs them no attempt.
    fn reconcile_outbox(&self, environment_id: &str, outcome: &FfiRpcAttachOutcome, now_ms: u64) {
        let (env, epoch) = (environment_id.to_owned(), outcome.attachment_epoch);
        if outcome.previous_socket.is_some() {
            let _ = self.composer_outbox.on_socket_swapped(env, epoch, now_ms);
        } else {
            let _ = self
                .composer_outbox
                .on_socket_reconnected(env, epoch, now_ms);
        }
    }

    pub(crate) fn attach_socket_prepare<F>(
        &self,
        environment_id: &str,
        socket_id: &str,
        now_ms: u64,
        build_managed_info: F,
    ) -> Result<(FfiRpcAttachOutcome, Option<PendingWake>), FfiNativeClientError>
    where
        F: FnOnce(u64) -> FfiManagedSocketInfo,
    {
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
        self.reconcile_outbox(environment_id, &outcome, now_ms);
        let managed_info = build_managed_info(outcome.attachment_epoch);
        let wake = {
            let mut guard = self.lock_runtime()?;
            guard.upsert_managed_socket_info(managed_info);
            guard.runtime.push_socket_state(
                environment_id.to_owned(),
                socket_id.to_owned(),
                true,
                outcome.attachment_epoch,
                None,
            );
            guard.take_wake()
        };
        Ok((outcome, wake))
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
        self.reconcile_outbox(environment_id, &outcome, now_ms);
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

    /// The authenticated refusal reason the Pen bridge recorded for exactly this close, if any.
    ///
    /// Pen gives one only when it refuses a dial, before the socket attaches. The managed socket
    /// listener hands that reason to the app, which decides whether the device was removed.
    fn close_refusal(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        close_code: Option<u16>,
    ) -> Result<Option<String>, FfiNativeClientError> {
        let info = self.lock_runtime()?.managed_socket_info(socket_id);
        Ok(info
            .filter(|i| {
                i.environment_id == environment_id
                    && i.attachment_epoch == attachment_epoch
                    && i.close_code == close_code
            })
            .and_then(|i| i.refusal_reason))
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
        let refusal =
            self.close_refusal(environment_id, socket_id, attachment_epoch, close_code)?;
        if attachment_epoch > 0
            && let Ok(report) = self.rpc.on_socket_closed_with_refusal(
                environment_id,
                socket_id,
                attachment_epoch,
                close_code,
                refusal.as_deref(),
            )
            && !report.was_active
        {
            // Already torn down on this epoch (e.g. closed synchronously by command pump);
            // skip duplicate SocketStateChanged notification.
            return Ok(());
        }
        // Fence and clear any buffered deltas, runtime run-lifecycle state, and unfinished
        // streaming Markdown for this disconnected environment so stale partial replies or run
        // guards never survive socket drops or concurrent flushes.
        let fence = self.next_stream_epoch();
        {
            let mut guard = self.lock_runtime()?;
            guard.advance_env_epoch(environment_id, fence);
            guard.runtime.clear_environment_run_state(environment_id);
        }
        let _ = self
            .thread_session
            .fence_environment_epoch(environment_id, fence);
        let closed_slots = {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            md.fence_environment(environment_id, fence)
        };
        for slot in closed_slots {
            let _ = slot.session.append_and_maybe_finish("", true);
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
        let active_key = {
            let guard = self.lock_runtime()?;
            if !guard.runtime.is_foreground() {
                None
            } else {
                surface_to_thread_key_core(guard.runtime.active_surface())
            }
        };
        let Some((environment_id, thread_id)) = active_key else {
            return Ok(None);
        };
        self.active_markdown_snapshot_for_internal(&environment_id, &thread_id)
    }

    pub(crate) fn active_markdown_snapshot_for_internal(
        &self,
        environment_id: &str,
        thread_id: &str,
    ) -> Result<Option<FfiMarkdownSnapshot>, FfiNativeClientError> {
        let key = (environment_id.to_owned(), thread_id.to_owned());
        let session = {
            let md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            md.get(&key).map(|slot| Arc::clone(&slot.session))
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
        let keep_key = if keep_active_surface {
            let guard = self.lock_runtime()?;
            surface_to_thread_key_core(guard.runtime.active_surface())
        } else {
            None
        };
        let evicted = {
            let mut md = self
                .active_markdown
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            if keep_active_surface {
                md.retain_only(keep_key.as_ref())
            } else {
                md.clear_all()
            }
        };
        let count = evicted.len() as u32;
        for slot in evicted {
            let _ = slot.session.append_and_maybe_finish("", true);
        }
        Ok(count)
    }

    pub(crate) fn mark_env_card_persist_failed(&self, environment_id: &str) {
        if let Ok(mut guard) = self.lock_runtime() {
            guard.mark_env_card_persist_failed(environment_id);
        }
    }

    pub(crate) fn clear_env_card_persist_failed(&self, environment_id: &str) {
        if let Ok(mut guard) = self.lock_runtime() {
            guard.clear_env_card_persist_failed(environment_id);
        }
    }

    pub(crate) fn is_env_card_persist_failed(&self, environment_id: &str) -> bool {
        self.lock_runtime().map_or(true, |guard| {
            guard.is_env_card_persist_failed(environment_id)
        })
    }

    pub(crate) fn managed_socket_info_internal(
        &self,
        socket_id: &str,
    ) -> Result<Option<FfiManagedSocketInfo>, FfiNativeClientError> {
        let guard = self.lock_runtime()?;
        Ok(guard.managed_socket_info(socket_id))
    }

    /// Send an outbound frame over a managed Pen socket, automatically routing eligible S0 Control
    /// frames through GSB1 binary framing when `include_schema_binary` is enabled AND the server
    /// granted `schema_binary`, while falling back cleanly to UTF-8 text when GSB1 is disabled,
    /// not negotiated, or ineligible (e.g. `transport_negotiate` or oversized payload).
    pub(crate) fn send_managed_text_internal(
        &self,
        socket_id: String,
        text: String,
    ) -> Result<(), FfiNativeClientError> {
        if socket_id.trim().is_empty() {
            return Err(FfiNativeClientError::InvalidInput {
                field: "socket_id".into(),
                reason: "must not be empty".into(),
            });
        }
        let use_gsb1 = {
            let guard = self.lock_runtime()?;
            match guard.managed_socket_policy(&socket_id) {
                Some((include_sb, is_speech)) => include_sb && !is_speech,
                None => self.default_include_schema_binary,
            }
        };

        if use_gsb1 && is_gsb1_control_eligible(&text) {
            match self.pen.send_schema_binary(socket_id.clone(), text.clone()) {
                Ok(()) => return Ok(()),
                Err(PenTransportError::NotNegotiated { .. }) => {
                    // Server did not grant SchemaBinary (or grant not yet received); fall back to UTF-8 text.
                }
                Err(e) => {
                    return Err(FfiNativeClientError::SubsystemFailed {
                        subsystem: "pen_transport".into(),
                        reason: redact_error_message(&e.to_string()),
                    });
                }
            }
        }

        self.pen
            .send_text(socket_id, text)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "pen_transport".into(),
                reason: redact_error_message(&e.to_string()),
            })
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
#[path = "outbox_swap_tests.rs"]
mod outbox_swap_tests;

#[cfg(test)]
#[path = "revocation_tests.rs"]
mod revocation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_client_ffi::types::default_native_client_config;
    use crate::pen_http_media_ffi::{PenHttpMedia, default_pen_http_media_config};
    use crate::pen_transport_ffi::{MAX_CONFIG_SOCKETS, PenChannel};

    #[test]
    fn megazord_direct_hints_validation_and_defaults_never_latch_global_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let hints_path = dir.path().join("goat-pen-direct-addrs.json");
        let hints_str = hints_path.to_string_lossy().into_owned();

        // 1. Default config keeps direct_hints_path = None (backwards compat) and safe >= 64 caps.
        let default_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        assert_eq!(default_cfg.direct_hints_path, None);
        assert_eq!(default_cfg.pen_transport.direct_hints_path, None);
        assert!(default_cfg.pen_transport.max_active_sockets >= 64);
        assert!(default_cfg.pen_transport.max_active_sockets <= MAX_CONFIG_SOCKETS);
        assert!(default_cfg.pen_transport.max_pending_opens >= 64);
        assert!(default_cfg.pen_transport.max_pending_opens <= MAX_CONFIG_SOCKETS);

        let inner_no_hints = MegazordInner::new(default_cfg).expect("default megazord");
        assert!(!inner_no_hints.pen.stats().direct_hint_cache);
        assert!(inner_no_hints.pen.direct_hint_cache().is_none());
        let media_before = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
        assert!(!media_before.has_direct_hint_cache());
        media_before.shutdown();
        drop(inner_no_hints);

        // 2. Invalid configs fail BEFORE latching process-wide direct hint owner or PenHttpMedia.
        let mut empty_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        empty_cfg.direct_hints_path = Some("   ".into());
        assert!(matches!(
            MegazordInner::new(empty_cfg),
            Err(FfiNativeClientError::InvalidConfig { .. })
        ));

        let mut conflict_cfg =
            default_native_client_config(conv_path.to_string_lossy().into_owned());
        conflict_cfg.direct_hints_path = Some(hints_str.clone());
        conflict_cfg.pen_transport.direct_hints_path =
            Some(dir.path().join("other.json").to_string_lossy().into_owned());
        assert!(matches!(
            MegazordInner::new(conflict_cfg),
            Err(FfiNativeClientError::InvalidConfig { .. })
        ));

        let mut bad_cap_cfg =
            default_native_client_config(conv_path.to_string_lossy().into_owned());
        bad_cap_cfg.direct_hints_path = Some(hints_str);
        bad_cap_cfg.pen_transport.max_active_sockets = 0;
        assert!(matches!(
            MegazordInner::new(bad_cap_cfg),
            Err(FfiNativeClientError::InvalidConfig { .. })
        ));
        let media_still_none =
            PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
        assert!(
            !media_still_none.has_direct_hint_cache(),
            "failed MegazordInner::new must not latch PenHttpMedia direct hint cache"
        );
        media_still_none.shutdown();
    }
}
