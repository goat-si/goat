//! [`super::MegazordInner`] construction, wake delivery and listener subscription, surface focus,
//! socket attach and close, and the active markdown slot.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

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
use crate::markdown_ffi::FfiMarkdownSnapshot;
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_http_media_ffi::set_shared_direct_hint_cache;
use crate::pen_transport_ffi::{PenTransportManager, pen_direct_hint_cache_open};
use crate::rpc_ffi::{FfiRpcAttachOutcome, HostRpcClientHandle};
use crate::supervisor_ffi::SupervisorHandle;
use crate::thread_session_ffi::{FfiClientSurface, ThreadSessionHandle};
use crate::workspace_ffi::WorkspaceHandle;

use super::super::convert::{surface_to_thread_key_core, surface_to_thread_key_ffi};
use super::super::metrics::AtomicBoundaryMetrics;
use super::super::types::{FfiNativeClientConfig, FfiNativeClientError, NativeClientWakeListener};
use super::{ActiveMarkdownMap, DbPersistWorker, MegazordInner, PendingWake, RuntimeState};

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
                reason: e.to_string(),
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
                        reason: e.to_string(),
                    }
                })?;
                let mgr = PenTransportManager::new_with_direct_hint_cache(
                    config.pen_transport,
                    Arc::clone(&cache),
                )
                .map_err(|e| FfiNativeClientError::InvalidConfig {
                    reason: e.to_string(),
                })?;
                set_shared_direct_hint_cache(channel, cache);
                mgr
            }
            None => PenTransportManager::new(config.pen_transport).map_err(|e| {
                FfiNativeClientError::InvalidConfig {
                    reason: e.to_string(),
                }
            })?,
        };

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
            runtime: Mutex::new(RuntimeState::new()),
            active_markdown: Mutex::new(ActiveMarkdownMap::new()),
            stream_epoch_counter: AtomicU64::new(0),
            metrics: AtomicBoundaryMetrics::default(),
            listener_failures: AtomicU64::new(0),
            cache_writes_enabled: AtomicBool::new(true),
        }))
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

    pub(crate) fn shrink_runtime(&self) -> Result<(), FfiNativeClientError> {
        let mut guard = self.lock_runtime()?;
        guard.runtime.shrink_to_fit();
        guard.known_shell_cards.clear();
        guard.deferred_supervisor_commands.shrink_to_fit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_client_ffi::types::default_native_client_config;
    use crate::pen_http_media_ffi::{PenHttpMedia, default_pen_http_media_config};
    use crate::pen_transport_ffi::{
        MAX_CONFIG_SOCKETS, PenChannel, PenTransportError, default_pen_transport_config,
        pen_new_identity,
    };

    #[test]
    fn megazord_direct_hints_path_wires_pen_transport_and_pen_http_media_and_survives_restart() {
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
        bad_cap_cfg.direct_hints_path = Some(hints_str.clone());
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

        // 3. Valid direct_hints_path wires the EXACT SAME Arc<PenDirectHintCache> into both
        //    PenTransportManager and PenHttpMedia (matching channel only) and persists learned IPs.
        let mut wired_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
        wired_cfg.direct_hints_path = Some(hints_str.clone());
        let inner_wired = MegazordInner::new(wired_cfg).expect("wired megazord");
        assert!(inner_wired.pen.stats().direct_hint_cache);

        let pen_cache = inner_wired
            .pen
            .direct_hint_cache()
            .expect("pen transport must hold shared PenDirectHintCache");
        let media_release = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
        assert!(media_release.has_direct_hint_cache());
        let media_cache = media_release
            .direct_hint_cache()
            .expect("PenHttpMedia::new must inherit shared PenDirectHintCache");
        assert!(
            Arc::ptr_eq(&pen_cache, &media_cache),
            "PenTransportManager and PenHttpMedia must share the exact same PenDirectHintCache"
        );
        let media_dev = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Dev));
        assert!(
            !media_dev.has_direct_hint_cache(),
            "Release hint cache must not leak into Dev PenHttpMedia"
        );
        media_dev.shutdown();

        // Record a learned LAN direct IP through the shared cache and verify on-disk persistence.
        let node = pen_new_identity().expect("node id");
        let phone = pen_new_identity().expect("phone id");
        let tok = pen_cache.dial_token(node.node_id.clone());
        let resv = pen_cache.observe_shared(
            tok.clone(),
            node.node_id.clone(),
            node.noise_pub_b64.clone(),
            phone.noise_pub_b64.clone(),
            "relay".into(),
            String::new(),
            false,
        );
        assert!(!resv.is_empty());
        pen_cache.complete_shared(
            resv,
            tok,
            node.node_id.clone(),
            node.noise_pub_b64.clone(),
            phone.noise_pub_b64.clone(),
            true,
            "ws://10.0.0.42:7000".into(),
            String::new(),
        );
        // Flush the background store writer barrier on an unrelated node id so the file is
        // synchronously published to disk without disturbing `node`'s learned hints.
        pen_cache
            .forget_stored_before("barrier-flush-node".into(), 0)
            .expect("flush direct hint store barrier");
        assert!(
            std::fs::read_to_string(&hints_path)
                .expect("hints file persisted")
                .contains("ws://10.0.0.42:7000")
        );

        media_release.shutdown();
        drop(media_release);
        drop(media_cache);
        drop(pen_cache);
        drop(inner_wired);

        // 4. Cold-start reload directly from disk proves learned LAN IPs survive process restart.
        let reloaded = crate::PenDirectHintCache::open_loopback_for_test(hints_path);
        assert!(reloaded.wait_loaded(10_000));
        let reload_tok = reloaded.dial_token(node.node_id.clone());
        let disk_hints_json =
            reloaded.shared_hints(reload_tok, node.node_id.clone(), node.noise_pub_b64.clone());
        assert!(
            disk_hints_json.contains("10.0.0.42:7000"),
            "learned LAN direct IP must reload from disk across cold start: {disk_hints_json}"
        );

        // 5. Re-open MegazordInner via pen_transport.direct_hints_path reuses the shared cache
        //    in both PenTransportManager and a freshly constructed PenHttpMedia.
        let mut restart_cfg =
            default_native_client_config(conv_path.to_string_lossy().into_owned());
        restart_cfg.pen_transport.direct_hints_path = Some(hints_str.clone());
        let inner_restarted = MegazordInner::new(restart_cfg).expect("restarted megazord");
        assert!(inner_restarted.pen.stats().direct_hint_cache);
        let restarted_cache = inner_restarted.pen.direct_hint_cache().expect("cache");
        let tok2 = restarted_cache.dial_token(node.node_id.clone());
        let hints_json =
            restarted_cache.shared_hints(tok2, node.node_id.clone(), node.noise_pub_b64.clone());
        assert!(
            hints_json.contains("10.0.0.42:7000"),
            "learned LAN direct IP must survive handle restart: {hints_json}"
        );
        let media_restarted = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
        assert!(Arc::ptr_eq(
            &restarted_cache,
            &media_restarted.direct_hint_cache().expect("media cache")
        ));
        media_restarted.shutdown();
        drop(inner_restarted);

        // 6. Direct PenTransportManager::new honors direct_hints_path and rejects a second file.
        let mut direct_pen_cfg = default_pen_transport_config();
        direct_pen_cfg.direct_hints_path = Some(hints_str);
        let direct_mgr = PenTransportManager::new(direct_pen_cfg).expect("direct pen manager");
        assert!(direct_mgr.stats().direct_hint_cache);
        direct_mgr.shutdown();

        let mut other_pen_cfg = default_pen_transport_config();
        other_pen_cfg.direct_hints_path = Some(
            dir.path()
                .join("second.json")
                .to_string_lossy()
                .into_owned(),
        );
        assert!(matches!(
            PenTransportManager::new(other_pen_cfg),
            Err(PenTransportError::InvalidArgument { .. })
        ));
    }
}
