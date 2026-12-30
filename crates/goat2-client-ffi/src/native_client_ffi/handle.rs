//! Unified, panic-contained, strictly synchronous UniFFI facade (`NativeClientHandle`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crate::cache::ConversationCache;
use crate::cache_shell_ffi::{CacheShellHandle, FfiShellCardCounts};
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
use crate::error::redact_error_message;
use crate::indexes::CardIndexes;
use crate::markdown_ffi::FfiMarkdownSnapshot;
use crate::notifications_ffi::NotificationCoordinatorHandle;
use crate::pen_transport_ffi::{PenOpenOptions, PenTransportManager};
use crate::rpc_ffi::{
    FfiRpcAttachOutcome, FfiRpcOutboundFrame, FfiRpcRequestSpec, HostRpcClientHandle,
};
use crate::shell_store_ffi::{FfiShellCardsPage, FfiShellSummary};
use crate::supervisor_ffi::{FfiSupervisorCommand, SupervisorHandle};
use crate::thread_session_ffi::{FfiClientSurface, ThreadSessionHandle};
use crate::workspace_ffi::WorkspaceHandle;

use super::pen_bridge::{
    InternalPenSocketBridge, next_managed_socket_policy_token, pump_supervisor_commands_internal,
};
use super::pipeline::MegazordInner;
use super::types::{
    FfiBoundaryMetrics, FfiManagedPassthroughMode, FfiManagedSocketInfo, FfiManagedSocketOptions,
    FfiNativeChangeBatch, FfiNativeClientConfig, FfiNativeClientError, FfiNativeIngestOutcome,
    FfiNativeLifecycleReport, FfiNativeQuiesceReport, FfiNativeTrimReport, FfiRootCardsPageQuery,
    ManagedSocketListener, NativeClientWakeListener,
};

/// Single unified Megazord UniFFI handle wiring all 10 M1 subsystems inside Rust with zero
/// FFI ping-pong, coordinated dual-SQLite `0xdead10cc` lifecycle, and atomic boundary telemetry.
#[derive(uniffi::Object)]
pub struct NativeClientHandle {
    inner: Arc<MegazordInner>,
}

fn guard_ffi<T>(
    f: impl FnOnce() -> Result<T, FfiNativeClientError>,
) -> Result<T, FfiNativeClientError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(FfiNativeClientError::Internal {
            reason: "panic caught at NativeClientHandle FFI boundary".into(),
        })
    })
}

#[uniffi::export]
impl NativeClientHandle {
    /// Construct a unified Megazord runtime coordinating all M1 subsystems and both SQLite stores.
    #[uniffi::constructor]
    pub fn new(config: FfiNativeClientConfig) -> Result<Arc<Self>, FfiNativeClientError> {
        guard_ffi(|| {
            let inner = MegazordInner::new(config)?;
            Ok(Arc::new(Self { inner }))
        })
    }

    // ---- Single coalesced wake & 64 KiB pull-drain surface ----

    /// Register the single unified pull-drain wake listener. Wakes immediately if changes exist.
    pub fn subscribe_wake(
        &self,
        listener: Arc<dyn NativeClientWakeListener>,
    ) -> Result<u64, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.subscribe_wake_internal(listener))
    }

    /// Remove the active wake listener if its `subscription_id` matches.
    pub fn unsubscribe_wake(&self, subscription_id: u64) -> Result<bool, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.unsubscribe_wake_internal(subscription_id))
    }

    /// Drain unified UI changes within `byte_budget` (`0` uses `64 KiB`). Re-arms wake when `!has_more`.
    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiNativeChangeBatch, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.drain_changes_internal(byte_budget))
    }

    /// Update the active visible UI surface across Supervisor, Workspace, ThreadSession, and Markdown.
    pub fn set_active_surface(
        &self,
        surface: FfiClientSurface,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.set_active_surface_internal(surface, now_ms))
    }

    // ---- Zero-ping-pong Pen / WS / RPC / Supervisor pipeline ----

    /// Open a Pen transport socket wired directly into the Rust pipeline via `InternalPenSocketBridge`
    /// so inbound frames NEVER bounce across FFI to Swift or Kotlin.
    pub fn open_managed_socket(
        &self,
        environment_id: String,
        options: PenOpenOptions,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        let managed_options = FfiManagedSocketOptions {
            include_schema_binary: self.inner.default_include_schema_binary,
            passthrough_mode: FfiManagedPassthroughMode::None,
            auto_reply_ping: true,
        };
        self.open_managed_socket_with_options(
            environment_id,
            options,
            managed_options,
            None,
            now_ms,
        )
    }

    /// Open a managed Pen transport socket with configurable `include_schema_binary` (GSB1 opt-in),
    /// inline Rust `ping`->`pong` keepalive reply, winning `path` & Noise `refusal_reason`
    /// reporting, and optional passthrough callback for unhandled host frames.
    pub fn open_managed_socket_with_options(
        &self,
        environment_id: String,
        options: PenOpenOptions,
        managed_options: FfiManagedSocketOptions,
        listener: Option<Arc<dyn ManagedSocketListener>>,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            if environment_id.trim().is_empty() {
                return Err(FfiNativeClientError::InvalidInput {
                    field: "environment_id".into(),
                    reason: "must not be empty".into(),
                });
            }
            let is_speech = crate::pen_transport_ffi::is_speech_route(&options.ws_path);
            let socket_id_for_policy = options.socket_id.clone();
            let policy_token = next_managed_socket_policy_token();
            let policy_inserted = {
                let mut guard = self.inner.lock_runtime()?;
                guard.record_managed_socket_policy_if_absent(
                    socket_id_for_policy.clone(),
                    policy_token,
                    managed_options.include_schema_binary,
                    is_speech,
                )
            };
            let bridge = Arc::new(InternalPenSocketBridge::new_with_options_and_token(
                Arc::downgrade(&self.inner),
                environment_id,
                now_ms,
                policy_token,
                is_speech,
                managed_options,
                listener,
            ));
            if let Err(e) = self.inner.pen.open_socket(options, bridge) {
                if policy_inserted && let Ok(mut guard) = self.inner.lock_runtime() {
                    guard.clear_managed_socket_policy_if_token(&socket_id_for_policy, policy_token);
                }
                return Err(FfiNativeClientError::SubsystemFailed {
                    subsystem: "pen_transport".into(),
                    reason: redact_error_message(&e.to_string()),
                });
            }
            Ok(())
        })
    }

    /// Send an outbound frame over a managed Pen socket, automatically routing eligible S0 Control
    /// frames through GSB1 binary framing when `include_schema_binary` is enabled AND the server
    /// granted `schema_binary`, while falling back cleanly to UTF-8 text otherwise.
    pub fn send_text(&self, socket_id: String, text: String) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.send_managed_text_internal(socket_id, text))
    }

    /// Read the last recorded open path and close/refusal diagnostics for a managed socket.
    pub fn managed_socket_info(
        &self,
        socket_id: String,
    ) -> Result<Option<FfiManagedSocketInfo>, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.managed_socket_info_internal(&socket_id))
    }

    /// Attach a transport socket directly across Supervisor, HostRpc, and Outbox in one Rust call.
    pub fn attach_socket(
        &self,
        environment_id: String,
        socket_id: String,
        now_ms: u64,
    ) -> Result<FfiRpcAttachOutcome, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            self.inner
                .attach_socket_internal(&environment_id, &socket_id, now_ms)
        })
    }

    /// Notify socket close directly across Supervisor and HostRpc in one Rust call.
    pub fn on_socket_closed(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        close_code: Option<u16>,
        reason: String,
        now_ms: u64,
    ) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            self.inner.on_socket_closed_internal(
                &environment_id,
                &socket_id,
                attachment_epoch,
                close_code,
                reason,
                now_ms,
            )
        })
    }

    /// Encode and send a host JSON-RPC request directly over the managed Pen socket (or return
    /// the encoded frame when sent over an external socket).
    ///
    /// Automatically normalizes M1-H2 logical domain method names (`notes.*`, `memory.*`,
    /// `git.*`, `live_view.*`) onto the exact `goat2-contracts::ClientFrame` snake_case wire tags.
    pub fn send_rpc_request(
        &self,
        mut spec: FfiRpcRequestSpec,
        socket_id: String,
        attachment_epoch: u64,
        client_request_id: Option<String>,
        send_via_pen: bool,
        now_ms: u64,
    ) -> Result<FfiRpcOutboundFrame, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            // Reap expired pending RPCs before checking capacity so timed-out requests
            // never permanently leak slots and exhaust `rpc_pending_requests`.
            let _ = self.inner.rpc.expire_deadlines(now_ms);
            spec.method =
                goat2_client_core::pipeline::canonical_host_ws_method(&spec.method).to_owned();
            let timeout_ms = spec.timeout_ms;
            let outbound = self
                .inner
                .rpc
                .begin_request(
                    spec,
                    socket_id.clone(),
                    attachment_epoch,
                    client_request_id,
                    now_ms,
                )
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "rpc".into(),
                    reason: e.to_string(),
                })?;
            if send_via_pen {
                if let Err(e) = self
                    .inner
                    .send_managed_text_internal(socket_id.clone(), outbound.payload_json.clone())
                {
                    if let Some(req_id) = outbound.request_id.clone() {
                        let _ = self.inner.rpc.cancel_request(req_id);
                    }
                    return Err(e);
                }
                if let (Some(id), Some(ms)) = (&outbound.request_id, timeout_ms) {
                    let timeout = std::time::Duration::from_millis(ms);
                    self.inner.pen.set_request_timeout(&socket_id, id, timeout);
                }
            }
            Ok(outbound)
        })
    }

    /// Cancel an in-flight RPC request by ID, freeing its `rpc_pending_requests` slot immediately
    /// when a caller times out or cancels its in-flight task.
    pub fn cancel_rpc_request(&self, request_id: String) -> Result<bool, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            let removed = self.inner.rpc.cancel_request(request_id).map_err(|e| {
                FfiNativeClientError::SubsystemFailed {
                    subsystem: "rpc".into(),
                    reason: e.to_string(),
                }
            })?;
            Ok(removed.is_some())
        })
    }

    /// Ingest one raw host JSON frame directly through the Rust-internal zero-ping-pong pipeline.
    pub fn ingest_raw_frame(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        raw_json: String,
        now_ms: u64,
    ) -> Result<FfiNativeIngestOutcome, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            self.inner.ingest_raw_frame_internal(
                &environment_id,
                &socket_id,
                attachment_epoch,
                raw_json,
                now_ms,
            )
        })
    }

    /// Read the active visible thread's incremental Markdown snapshot without crossing FFI per token.
    pub fn active_markdown_snapshot(
        &self,
    ) -> Result<Option<FfiMarkdownSnapshot>, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.active_markdown_snapshot_internal())
    }

    /// Read the active incremental Markdown snapshot strictly scoped to `(environment_id, thread_id)`.
    pub fn active_markdown_snapshot_for_thread(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<Option<FfiMarkdownSnapshot>, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            self.inner
                .active_markdown_snapshot_for_internal(&environment_id, &thread_id)
        })
    }

    /// Ergonomic indexed page query over SQLite v3 `shell_cards` (`root_only`, `priority_only`,
    /// `launcher_key`, `project_key`, `environment_id`, `search`, `limit`, `cursor`).
    pub fn query_root_cards_page(
        &self,
        query: FfiRootCardsPageQuery,
    ) -> Result<FfiShellCardsPage, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.query_root_cards_page_internal(query))
    }

    /// Materialized O(1) per-machine, per-launcher, and per-project counts from SQLite v3 `shell_store`.
    pub fn shell_summary_counts(&self) -> Result<FfiShellSummary, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.shell_summary_counts_internal())
    }

    /// Explicitly hydrate in-memory `CardIndexes` from SQLite v3 `shell_store`, returning the count
    /// of hydrated cards (also executed automatically on cold-start `NativeClientHandle::new`).
    pub fn hydrate_card_indexes(&self) -> Result<u64, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.hydrate_card_indexes_sync_internal())
    }

    /// Read persisted `card_sync_cursor` for `environment_id` from SQLite (no 512 KiB cap).
    pub fn get_card_sync_cursor(
        &self,
        environment_id: String,
    ) -> Result<Option<String>, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.get_card_sync_cursor_internal(&environment_id))
    }

    /// Persist `card_sync_cursor` for `environment_id` in SQLite (no 512 KiB cap) after draining
    /// any pending v3 `shell_cards` writes so a stored cursor never outruns its persisted cards.
    pub fn set_card_sync_cursor(
        &self,
        environment_id: String,
        cursor: String,
    ) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            self.inner
                .set_card_sync_cursor_internal(&environment_id, cursor)
        })
    }

    /// Clear any persisted `card_sync_cursor` (single-row or multi-chunk) for `environment_id`.
    pub fn clear_card_sync_cursor(
        &self,
        environment_id: String,
    ) -> Result<(), FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.clear_card_sync_cursor_internal(&environment_id))
    }

    /// Read authoritative global and per-environment shell card counts backed by SQLite v3
    /// `shell_store` (plus sibling bot counts when present).
    pub fn shell_cards_summary(&self) -> Result<FfiShellCardCounts, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.shell_cards_summary_internal())
    }

    // ---- Coordinated dual-SQLite 0xdead10cc lifecycle ----

    pub fn will_resign_active(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.will_resign_active_internal(now_ms))
    }

    /// Atomically quiesce and close BOTH `conversations.sqlite` and sibling `shell-store.sqlite`
    /// plus freeze supervisor/workspace activity (`safe_to_suspend == true` proves 0 open FDs).
    pub fn quiesce_and_close(
        &self,
        deadline_ms: u64,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.quiesce_and_close_internal(deadline_ms, now_ms))
    }

    pub fn did_enter_background(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.quiesce_and_close_internal(20, now_ms))
    }

    pub fn background_time_expiring(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.background_time_expiring_internal(now_ms))
    }

    /// Advance lifecycle generation and resume writes across BOTH SQLite pools and Supervisor.
    pub fn resume_writes(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.resume_writes_internal(now_ms))
    }

    pub fn trim_memory(
        &self,
        keep_active_surface: bool,
    ) -> Result<FfiNativeTrimReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.trim_memory_internal(keep_active_surface))
    }

    pub fn shutdown(&self, now_ms: u64) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.shutdown_internal(now_ms))
    }

    // ---- Lock-free FFI boundary telemetry ----

    /// Read lock-free atomic FFI boundary telemetry without perturbing `ffi_calls_total`.
    pub fn ffi_metrics(&self) -> FfiBoundaryMetrics {
        self.inner.metrics.snapshot()
    }

    // ---- Subsystem handle accessors (100% backward-compatible direct access) ----

    pub fn pen_transport(&self) -> Arc<PenTransportManager> {
        Arc::clone(&self.inner.pen)
    }

    pub fn supervisor(&self) -> Arc<SupervisorHandle> {
        Arc::clone(&self.inner.supervisor)
    }

    pub fn rpc(&self) -> Arc<HostRpcClientHandle> {
        Arc::clone(&self.inner.rpc)
    }

    pub fn engine(&self) -> Arc<ClientCoreEngine> {
        Arc::clone(&self.inner.engine)
    }

    pub fn card_indexes(&self) -> Arc<CardIndexes> {
        Arc::clone(&self.inner.card_indexes)
    }

    pub fn workspace(&self) -> Arc<WorkspaceHandle> {
        Arc::clone(&self.inner.workspace)
    }

    pub fn thread_session(&self) -> Arc<ThreadSessionHandle> {
        Arc::clone(&self.inner.thread_session)
    }

    pub fn composer_outbox(&self) -> Arc<ComposerOutboxHandle> {
        Arc::clone(&self.inner.composer_outbox)
    }

    pub fn conversation_cache(&self) -> Arc<ConversationCache> {
        Arc::clone(&self.inner.conversation_cache)
    }

    pub fn shell_cache(&self) -> Arc<CacheShellHandle> {
        Arc::clone(&self.inner.shell_cache)
    }

    pub fn diff_read(&self) -> Arc<DiffReadStoreHandle> {
        Arc::clone(&self.inner.diff_read)
    }

    pub fn files(&self) -> Arc<FilesStoreHandle> {
        Arc::clone(&self.inner.files)
    }

    pub fn terminal(&self) -> Arc<TerminalStoreHandle> {
        Arc::clone(&self.inner.terminal)
    }

    pub fn prs(&self) -> Arc<PrStoreHandle> {
        Arc::clone(&self.inner.prs)
    }

    pub fn git_write(&self) -> Arc<GitWriteStoreHandle> {
        Arc::clone(&self.inner.git_write)
    }

    pub fn notes(&self) -> Arc<NotesStoreHandle> {
        Arc::clone(&self.inner.notes)
    }

    pub fn memory(&self) -> Arc<MemoryStoreHandle> {
        Arc::clone(&self.inner.memory)
    }

    pub fn media_studio(&self) -> Arc<MediaStudioStoreHandle> {
        Arc::clone(&self.inner.media_studio)
    }

    pub fn live_view(&self) -> Arc<LiveViewStoreHandle> {
        Arc::clone(&self.inner.live_view)
    }

    pub fn deep_links(&self) -> Arc<DeepLinkRouterHandle> {
        Arc::clone(&self.inner.deep_links)
    }

    pub fn preferences(&self) -> Arc<PreferencesStoreHandle> {
        Arc::clone(&self.inner.preferences)
    }

    pub fn diagnostics(&self) -> Arc<DiagnosticsCollectorHandle> {
        Arc::clone(&self.inner.diagnostics)
    }

    pub fn notifications(&self) -> Arc<NotificationCoordinatorHandle> {
        Arc::clone(&self.inner.notifications)
    }
}

/// Not called by an app today, so not exported.
impl NativeClientHandle {
    /// Drain pending Supervisor commands inside Rust, executing socket closes on Pen directly.
    pub fn pump_supervisor_commands(
        &self,
        now_ms: u64,
    ) -> Result<Vec<FfiSupervisorCommand>, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            let _ = self.inner.rpc.expire_deadlines(now_ms);
            pump_supervisor_commands_internal(&self.inner, now_ms)
        })
    }

    /// Ingest a batch of raw host JSON frames in order inside one Rust call.
    pub fn ingest_raw_batch(
        &self,
        environment_id: String,
        socket_id: String,
        attachment_epoch: u64,
        frames: Vec<String>,
        now_ms: u64,
    ) -> Result<u64, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| {
            let mut processed = 0u64;
            for raw_json in frames {
                let _ = self.inner.ingest_raw_frame_internal(
                    &environment_id,
                    &socket_id,
                    attachment_epoch,
                    raw_json,
                    now_ms,
                )?;
                processed = processed.saturating_add(1);
            }
            Ok(processed)
        })
    }

    /// Flush due OPT-7 coalescing windows and dirty sibling shell cards inside Rust.
    pub fn flush_coalesced(&self, now_ms: u64) -> Result<u64, FfiNativeClientError> {
        self.inner.metrics.inc_ffi_call();
        guard_ffi(|| self.inner.flush_coalesced_internal(now_ms))
    }

    /// Reset atomic FFI boundary telemetry counters at the start of a benchmark window.
    pub fn reset_ffi_metrics(&self) {
        self.inner.metrics.reset();
    }
}

#[cfg(test)]
impl NativeClientHandle {
    pub(super) fn megazord(&self) -> &MegazordInner {
        &self.inner
    }
}
