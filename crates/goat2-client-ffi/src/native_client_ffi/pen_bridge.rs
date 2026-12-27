//! Rust-internal `PenSocketListener` bridge eliminating Pen -> Swift/Kotlin -> Rust FFI ping-pong.
//!
//! When a socket is opened via [`super::NativeClientHandle::open_managed_socket`] or
//! [`super::NativeClientHandle::open_managed_socket_with_options`], this bridge receives
//! `on_open`, `on_text_frame`, `on_binary_frame`, and `on_close` directly on the internal
//! `"goat-pen-rs"` Tokio runtime and pipes them straight into `SupervisorHandle`,
//! `HostRpcClientHandle`, `ClientCoreEngine`, `CardIndexes`, `WorkspaceHandle`,
//! `ThreadSessionHandle`, SQLite caches, and `StreamingMarkdownSession` — handling inline
//! `ping`->`pong`, zstd/GSB1 negotiation, winning `path`, Noise `refusal_reason`, and optional
//! passthrough callbacks without unnecessary FFI round-trips.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_client_core::rpc::MAX_RPC_FRAME_BYTES;

use crate::pen_transport_ffi::{PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener};
use crate::supervisor_ffi::{
    FfiSupervisorCommand, FfiSupervisorEvictionReason, FfiSupervisorFreezeReason,
};

use super::ingest::parser::peek_frame_envelope;
use super::pipeline::MegazordInner;
use super::types::{
    FfiManagedPassthroughFrame, FfiManagedPassthroughMode, FfiManagedSocketCloseEvent,
    FfiManagedSocketInfo, FfiManagedSocketOpenEvent, FfiManagedSocketOptions,
    ManagedSocketListener,
};

#[cfg(test)]
#[path = "pen_bridge_tests.rs"]
mod tests;

fn path_to_u8(path: PenPathKind) -> u8 {
    match path {
        PenPathKind::Direct => 1,
        PenPathKind::Relay => 2,
        PenPathKind::Unknown => 0,
    }
}

fn path_from_u8(v: u8) -> PenPathKind {
    match v {
        1 => PenPathKind::Direct,
        2 => PenPathKind::Relay,
        _ => PenPathKind::Unknown,
    }
}

/// Monotonic per-open token fencing `managed_socket_policies` against duplicate opens and
/// delayed `on_close` callbacks when a `socket_id` is reused (`P1-3`).
static NEXT_BRIDGE_POLICY_TOKEN: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_managed_socket_policy_token() -> u64 {
    NEXT_BRIDGE_POLICY_TOKEN.fetch_add(1, Ordering::SeqCst)
}

/// Internal Rust implementation of [`PenSocketListener`] holding a `Weak<MegazordInner>` so
/// dropping [`super::NativeClientHandle`] never leaks a reference cycle.
pub(crate) struct InternalPenSocketBridge {
    inner: Weak<MegazordInner>,
    environment_id: String,
    policy_token: u64,
    is_speech: bool,
    include_schema_binary: bool,
    auto_reply_ping: bool,
    passthrough_mode: FfiManagedPassthroughMode,
    listener: Option<Arc<dyn ManagedSocketListener>>,
    attachment_epoch: AtomicU64,
    last_path: AtomicU8,
    close_notified: AtomicBool,
    base_now_ms: u64,
    started_wall_ms: u64,
    last_observed_now_ms: AtomicU64,
}

impl Drop for InternalPenSocketBridge {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(listener)));
        }
    }
}

impl InternalPenSocketBridge {
    #[cfg(test)]
    pub(crate) fn new(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
    ) -> Self {
        Self::new_with_options(
            inner,
            environment_id,
            initial_now_ms,
            false,
            super::types::default_managed_socket_options(),
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_speech(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
        is_speech: bool,
    ) -> Self {
        Self::new_with_options(
            inner,
            environment_id,
            initial_now_ms,
            is_speech,
            super::types::default_managed_socket_options(),
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_options(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
        is_speech: bool,
        options: FfiManagedSocketOptions,
        listener: Option<Arc<dyn ManagedSocketListener>>,
    ) -> Self {
        Self::new_with_options_and_token(
            inner,
            environment_id,
            initial_now_ms,
            next_managed_socket_policy_token(),
            is_speech,
            options,
            listener,
        )
    }

    pub(crate) fn new_with_options_and_token(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
        policy_token: u64,
        is_speech: bool,
        options: FfiManagedSocketOptions,
        listener: Option<Arc<dyn ManagedSocketListener>>,
    ) -> Self {
        Self::with_wall_clock(
            inner,
            environment_id,
            (initial_now_ms, Self::system_now_ms()),
            policy_token,
            is_speech,
            options,
            listener,
        )
    }

    fn with_wall_clock(
        inner: Weak<MegazordInner>,
        environment_id: String,
        (initial_now_ms, started_wall_ms): (u64, u64),
        policy_token: u64,
        is_speech: bool,
        options: FfiManagedSocketOptions,
        listener: Option<Arc<dyn ManagedSocketListener>>,
    ) -> Self {
        Self {
            inner,
            environment_id,
            policy_token,
            is_speech,
            include_schema_binary: options.include_schema_binary,
            auto_reply_ping: options.auto_reply_ping,
            passthrough_mode: options.passthrough_mode,
            listener,
            attachment_epoch: AtomicU64::new(0),
            last_path: AtomicU8::new(path_to_u8(PenPathKind::Unknown)),
            close_notified: AtomicBool::new(false),
            base_now_ms: initial_now_ms,
            started_wall_ms,
            last_observed_now_ms: AtomicU64::new(initial_now_ms),
        }
    }

    fn system_now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .unwrap_or(0)
    }

    /// Wall-clock timestamp monotonically clamped via `fetch_max` + `last_observed_now_ms` so
    /// timestamps advance across OS sleep (unlike `Instant` which pauses on iOS/macOS sleep) while
    /// never regressing on backward NTP adjustments.
    fn current_ts_ms(&self) -> u64 {
        self.current_ts_ms_at(Self::system_now_ms())
    }

    fn current_ts_ms_at(&self, wall_now_ms: u64) -> u64 {
        let elapsed = wall_now_ms.saturating_sub(self.started_wall_ms);
        let candidate = self.base_now_ms.saturating_add(elapsed);
        let prev = self
            .last_observed_now_ms
            .fetch_max(candidate, Ordering::Relaxed);
        candidate.max(prev)
    }

    fn handle_inbound_text(
        &self,
        inner: &MegazordInner,
        socket_id: String,
        generation: u64,
        text: String,
    ) {
        // P1-6: Reject oversized frames BEFORE `peek_frame_envelope` parses or allocates.
        if text.len() > MAX_RPC_FRAME_BYTES {
            return;
        }
        let now_ms = self.current_ts_ms();
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);

        // R1 P2-1: Peek ONCE per inbound frame — reuse the peeked envelope for both inline
        // `ping` -> `pong` handling AND `ingest_raw_frame_with_peek` (never double-peek frames
        // mentioning `"ping"`), and enforce stale-socket fencing on `ping` replies too.
        let peek = peek_frame_envelope(&text);
        if self.auto_reply_ping
            && let Some(env) = peek.envelope.as_ref()
            && let Some(pong_json) = env.build_pong_reply(now_ms)
        {
            if !inner.is_rpc_attachment_active(&self.environment_id, &socket_id, epoch) {
                inner.metrics.inc_offscreen_suppressed();
                return;
            }
            inner.metrics.inc_rust_internal_event();
            let _ = inner.supervisor.on_socket_activity(
                self.environment_id.clone(),
                socket_id.clone(),
                now_ms,
            );
            let _ = inner.send_managed_text_internal(socket_id, pong_json);
            return;
        }

        let Ok(report) = inner.ingest_raw_frame_with_peek(
            &self.environment_id,
            &socket_id,
            epoch,
            &text,
            &peek,
            now_ms,
        ) else {
            return;
        };

        if report.stale_socket {
            return;
        }

        let should_forward = match self.passthrough_mode {
            FfiManagedPassthroughMode::None => false,
            FfiManagedPassthroughMode::UnhandledOnly => !report.handled_by_rust,
            FfiManagedPassthroughMode::AllNonPing => true,
        };
        if should_forward && let Some(ref listener) = self.listener {
            let frame = FfiManagedPassthroughFrame {
                environment_id: self.environment_id.clone(),
                socket_id,
                generation,
                attachment_epoch: epoch,
                frame_type: report.frame_type,
                raw_json: text,
            };
            let listener = Arc::clone(listener);
            let ok = matches!(
                catch_unwind(AssertUnwindSafe(|| listener.on_passthrough_frame(frame))),
                Ok(Ok(()))
            );
            let _ = catch_unwind(AssertUnwindSafe(move || drop(listener)));
            if !ok {
                inner.listener_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

static NEXT_ZSTD_OFFER_SEQ: AtomicU64 = AtomicU64::new(1);

impl PenSocketListener for InternalPenSocketBridge {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        self.last_path.store(path_to_u8(path), Ordering::SeqCst);

        // Offer `client_ws.zstd/1` and `client-ping/1` (+ pinned dict, and GSB1 when `include_schema_binary == true`)
        // BEFORE `attach_socket_internal` publishes `SocketStateChanged { connected: true }` so
        // `transport_negotiate` is deterministically frame #0 in `slot.outbound` even when
        // `wake_armed == false` and a concurrent `drain_changes` immediately enqueues `subscribe_cards`.
        // Use a bounded `req_id` (`<= 48` bytes) so valid 128-byte `socket_id`s never trip
        // `record_zstd_offer`'s 128-byte `req_id` cap.
        if !self.is_speech {
            let seq = NEXT_ZSTD_OFFER_SEQ.fetch_add(1, Ordering::Relaxed);
            let req_id = format!("zstd-{generation}-{seq}");
            let _ =
                inner
                    .pen
                    .offer_for_managed_socket(&socket_id, req_id, self.include_schema_binary);
        }
        if let Ok(mut guard) = inner.lock_runtime() {
            guard.upsert_managed_socket_policy_fenced(
                socket_id.clone(),
                self.policy_token,
                self.include_schema_binary,
                self.is_speech,
            );
        }
        // R1 P1-4: Record `self.attachment_epoch` and `managed_socket_info` BEFORE delivering the
        // `SocketStateChanged { connected: true }` wake so a wake listener calling
        // `managed_socket_info(socket_id)` or closing re-entrantly always sees live open state!
        let now_ms = self.current_ts_ms();
        match inner.attach_socket_prepare(&self.environment_id, &socket_id, now_ms, |epoch| {
            self.attachment_epoch.store(epoch, Ordering::SeqCst);
            FfiManagedSocketInfo {
                environment_id: self.environment_id.clone(),
                socket_id: socket_id.clone(),
                generation,
                attachment_epoch: epoch,
                connected: true,
                path,
                close_code: None,
                close_reason: None,
                clean: None,
                refusal_reason: None,
                error: None,
                include_schema_binary: self.include_schema_binary,
            }
        }) {
            Ok((outcome, pending_wake)) => {
                if let Some(pending) = pending_wake {
                    let _ = inner.deliver_wake(pending);
                }
                if let Some(ref listener) = self.listener {
                    let event = FfiManagedSocketOpenEvent {
                        environment_id: self.environment_id.clone(),
                        socket_id,
                        generation,
                        attachment_epoch: outcome.attachment_epoch,
                        path,
                    };
                    let listener = Arc::clone(listener);
                    let ok = matches!(
                        catch_unwind(AssertUnwindSafe(|| listener.on_open(event))),
                        Ok(Ok(()))
                    );
                    let _ = catch_unwind(AssertUnwindSafe(move || drop(listener)));
                    if !ok {
                        inner.listener_failures.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(())
            }
            Err(_) => Err(PenListenerError::Failed {
                reason: "internal megazord socket attach failed".into(),
            }),
        }
    }

    fn on_text_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        self.handle_inbound_text(&inner, socket_id, generation, text);
        Ok(())
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        // Decode UTF-8 JSON payloads sent over binary frames without bouncing through foreign code.
        if let Ok(text) = String::from_utf8(data) {
            self.handle_inbound_text(&inner, socket_id, generation, text);
        }
        Ok(())
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);
        let path = path_from_u8(self.last_path.load(Ordering::SeqCst));
        let now_ms = self.current_ts_ms();

        if let Ok(mut guard) = inner.lock_runtime() {
            guard.clear_managed_socket_policy_if_token(&event.socket_id, self.policy_token);
            guard.upsert_managed_socket_info(FfiManagedSocketInfo {
                environment_id: self.environment_id.clone(),
                socket_id: event.socket_id.clone(),
                generation: event.generation,
                attachment_epoch: epoch,
                connected: false,
                path,
                close_code: Some(event.code),
                close_reason: Some(event.reason.clone()),
                clean: Some(event.clean),
                refusal_reason: event.refusal_reason.clone(),
                error: event.error.clone(),
                include_schema_binary: self.include_schema_binary,
            });
        }

        let _ = inner.on_socket_closed_internal(
            &self.environment_id,
            &event.socket_id,
            epoch,
            Some(event.code),
            event.reason.clone(),
            now_ms,
        );

        if let Some(ref listener) = self.listener
            && !self.close_notified.swap(true, Ordering::SeqCst)
        {
            let close_event = FfiManagedSocketCloseEvent {
                environment_id: self.environment_id.clone(),
                socket_id: event.socket_id,
                generation: event.generation,
                attachment_epoch: epoch,
                code: event.code,
                reason: event.reason,
                clean: event.clean,
                refusal_reason: event.refusal_reason,
                error: event.error,
            };
            let listener = Arc::clone(listener);
            let ok = matches!(
                catch_unwind(AssertUnwindSafe(|| listener.on_close(close_event))),
                Ok(Ok(()))
            );
            let _ = catch_unwind(AssertUnwindSafe(move || drop(listener)));
            if !ok {
                inner.listener_failures.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

fn execute_close_socket_command(
    inner: &MegazordInner,
    environment_id: &str,
    socket_id: &str,
    reason: &crate::supervisor_ffi::FfiSupervisorEvictionReason,
    now_ms: u64,
) {
    let reason_text = format!("{reason:?}");
    let attached_epoch = inner
        .rpc
        .snapshot()
        .ok()
        .and_then(|snap| {
            snap.attached_sockets
                .into_iter()
                .find(|s| s.environment_id == environment_id && s.socket_id == socket_id)
                .map(|s| s.attachment_epoch)
        })
        .unwrap_or(0);
    let _ = inner
        .pen
        .close_socket(socket_id.to_owned(), 1000, reason_text.clone());
    // Tear down synchronously once with the exact attachment_epoch; if Pen later fires
    // `on_close` for the same epoch, `on_socket_closed_internal` detects `!was_active`
    // and skips duplicate `SocketStateChanged` emission.
    let _ = inner.on_socket_closed_internal(
        environment_id,
        socket_id,
        attached_epoch,
        Some(1000),
        reason_text,
        now_ms,
    );
}

/// True for stale background close/freeze directives that must be discarded whenever a newer
/// lifecycle transition has already superseded the quiesce epoch.
///
/// Mirrors `ConnectionGovernor`'s `is_stale_background_command`: preserves non-background freeze
/// reasons (`HiddenTab`, `BackgroundSurface`) so a hidden tab or background surface never loses
/// its freeze directive across a rapid quiesce/resume cycle.
pub(crate) fn is_stale_quiesce_command(cmd: &FfiSupervisorCommand) -> bool {
    matches!(
        cmd,
        FfiSupervisorCommand::CloseSocket {
            reason: FfiSupervisorEvictionReason::Background,
            ..
        } | FfiSupervisorCommand::FreezeSubscriptions {
            reason: FfiSupervisorFreezeReason::AppBackground
                | FfiSupervisorFreezeReason::AppResigning,
        }
    )
}

/// During background quiesce: pump and execute all `CloseSocket` directives immediately on Pen
/// while the lifecycle `epoch` remains current. If a newer lifecycle transition (such as a
/// re-entrant `resume_writes`) advances `lifecycle_epoch` before or during command drain, discard
/// stale `CloseSocket { reason: Background }` and `FreezeSubscriptions` commands while deferring
/// all remaining non-stale commands for `pump_supervisor_commands`.
pub(crate) fn pump_quiesce_close_commands_internal(
    inner: &MegazordInner,
    epoch: u64,
    now_ms: u64,
) -> Result<(), super::types::FfiNativeClientError> {
    if inner
        .lifecycle_epoch
        .load(std::sync::atomic::Ordering::SeqCst)
        != epoch
    {
        return Ok(());
    }
    let commands = inner.supervisor.take_commands().map_err(|e| {
        super::types::FfiNativeClientError::SubsystemFailed {
            subsystem: "supervisor".into(),
            reason: e.to_string(),
        }
    })?;
    for cmd in commands {
        let epoch_current = inner
            .lifecycle_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
            == epoch;
        if !epoch_current {
            if !is_stale_quiesce_command(&cmd)
                && let Ok(mut guard) = inner.lock_runtime()
            {
                guard.push_deferred_supervisor_command(cmd);
            }
            continue;
        }
        match cmd {
            FfiSupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => {
                execute_close_socket_command(inner, &environment_id, &socket_id, &reason, now_ms);
            }
            FfiSupervisorCommand::FreezeSubscriptions { .. }
            | FfiSupervisorCommand::UnfreezeSubscriptions => {
                if is_stale_quiesce_command(&cmd) {
                    // Serialize under `self.lifecycle` -> `self.runtime` checked against `epoch`
                    // so a racing `resume_writes_internal` purge can NEVER be followed by a late
                    // stale `FreezeSubscriptions { AppBackground | AppResigning }` push.
                    let _ = inner.apply_if_epoch_current(epoch, false, || {
                        let mut guard = inner.lock_runtime()?;
                        guard.push_deferred_supervisor_command(cmd);
                        Ok(())
                    });
                } else if let Ok(mut guard) = inner.lock_runtime() {
                    guard.push_deferred_supervisor_command(cmd);
                }
            }
            FfiSupervisorCommand::DialSocket { .. }
            | FfiSupervisorCommand::SendKeepalivePing { .. }
            | FfiSupervisorCommand::ProbeSocket { .. } => {}
        }
    }
    Ok(())
}

/// Drain pending [`FfiSupervisorCommand`]s inside Rust and execute transport close/teardown
/// directives directly on [`crate::PenTransportManager`], returning remaining declarative commands
/// (e.g. `DialSocket` / `SendKeepalivePing`) that need host transport parameters.
pub(crate) fn pump_supervisor_commands_internal(
    inner: &Arc<MegazordInner>,
    now_ms: u64,
) -> Result<Vec<FfiSupervisorCommand>, super::types::FfiNativeClientError> {
    let mut deferred = {
        let mut guard = inner.lock_runtime()?;
        std::mem::take(&mut guard.deferred_supervisor_commands)
            .into_iter()
            .collect::<Vec<_>>()
    };
    let commands = inner.supervisor.take_commands().map_err(|e| {
        super::types::FfiNativeClientError::SubsystemFailed {
            subsystem: "supervisor".into(),
            reason: e.to_string(),
        }
    })?;
    deferred.extend(commands);
    let mut unhandled = Vec::new();
    for cmd in deferred {
        match &cmd {
            FfiSupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => {
                execute_close_socket_command(inner, environment_id, socket_id, reason, now_ms);
            }
            _ => unhandled.push(cmd),
        }
    }
    Ok(unhandled)
}
