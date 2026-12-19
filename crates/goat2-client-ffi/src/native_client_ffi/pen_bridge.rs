//! Rust-internal `PenSocketListener` bridge eliminating Pen -> Swift/Kotlin -> Rust FFI ping-pong.
//!
//! When a socket is opened via [`super::NativeClientHandle::open_managed_socket`], this bridge
//! receives `on_open`, `on_text_frame`, `on_binary_frame`, and `on_close` directly on the
//! internal `"goat-pen-rs"` Tokio runtime and pipes them straight into `SupervisorHandle`,
//! `HostRpcClientHandle`, `ClientCoreEngine`, `WorkspaceHandle`, `ThreadSessionHandle`, SQLite
//! caches, and `StreamingMarkdownSession` without crossing the FFI boundary.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;

use crate::pen_transport_ffi::{PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener};
use crate::supervisor_ffi::FfiSupervisorCommand;

use super::pipeline::MegazordInner;

/// Internal Rust implementation of [`PenSocketListener`] holding a `Weak<MegazordInner>` so
/// dropping [`super::NativeClientHandle`] never leaks a reference cycle.
pub(crate) struct InternalPenSocketBridge {
    inner: Weak<MegazordInner>,
    environment_id: String,
    attachment_epoch: AtomicU64,
    base_now_ms: u64,
    started_at: Instant,
    last_ts_ms: AtomicU64,
}

impl InternalPenSocketBridge {
    pub(crate) fn new(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
    ) -> Self {
        Self {
            inner,
            environment_id,
            attachment_epoch: AtomicU64::new(0),
            base_now_ms: initial_now_ms,
            started_at: Instant::now(),
            last_ts_ms: AtomicU64::new(initial_now_ms),
        }
    }

    /// Monotonic elapsed timestamp anchored to `base_now_ms` so supervisor idle/keepalive timers
    /// and OPT-7 48ms coalescing windows advance in real elapsed milliseconds without regressing.
    fn current_ts_ms(&self) -> u64 {
        let elapsed = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let candidate = self.base_now_ms.saturating_add(elapsed);
        let prev = self.last_ts_ms.fetch_max(candidate, Ordering::Relaxed);
        candidate.max(prev)
    }
}

impl PenSocketListener for InternalPenSocketBridge {
    fn on_open(
        &self,
        socket_id: String,
        _generation: u64,
        _path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let now_ms = self.current_ts_ms();
        match inner.attach_socket_internal(&self.environment_id, &socket_id, now_ms) {
            Ok(outcome) => {
                self.attachment_epoch
                    .store(outcome.attachment_epoch, Ordering::SeqCst);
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
        _generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);
        let now_ms = self.current_ts_ms();
        let _ =
            inner.ingest_raw_frame_internal(&self.environment_id, &socket_id, epoch, text, now_ms);
        Ok(())
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        _generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        // Decode UTF-8 JSON payloads sent over binary frames without bouncing through foreign code.
        if let Ok(text) = String::from_utf8(data) {
            let epoch = self.attachment_epoch.load(Ordering::SeqCst);
            let now_ms = self.current_ts_ms();
            let _ = inner.ingest_raw_frame_internal(
                &self.environment_id,
                &socket_id,
                epoch,
                text,
                now_ms,
            );
        }
        Ok(())
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);
        let now_ms = self.current_ts_ms();
        let _ = inner.on_socket_closed_internal(
            &self.environment_id,
            &event.socket_id,
            epoch,
            Some(event.code),
            event.reason,
            now_ms,
        );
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

/// During background quiesce: pump and execute all `CloseSocket` directives immediately on Pen
/// while the lifecycle `epoch` remains current. If a newer lifecycle transition (such as a
/// re-entrant `resume_writes`) advances `lifecycle_epoch` before or during command drain, NEVER
/// discard non-`CloseSocket` commands — defer all remaining commands for `pump_supervisor_commands`.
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
            if let Ok(mut guard) = inner.lock_runtime() {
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
                if let Ok(mut guard) = inner.lock_runtime() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_client_ffi::types::default_native_client_config;

    #[test]
    fn pen_bridge_routes_open_text_close_with_zero_ffi_calls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");
        let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-pen".into(), 10_000);

        bridge
            .on_open("sock-pen-1".into(), 1, PenPathKind::Direct)
            .expect("on_open");
        let epoch = bridge.attachment_epoch.load(Ordering::SeqCst);
        assert!(epoch >= 1);

        let frame = serde_json::json!({
            "type": "text_append",
            "threadId": "thr-pen",
            "itemId": "item-pen",
            "offset": 0,
            "text": "zero ping pong",
            "isFinal": true
        })
        .to_string();
        bridge
            .on_text_frame("sock-pen-1".into(), 1, frame)
            .expect("on_text_frame");

        let metrics = inner.metrics.snapshot();
        assert_eq!(metrics.rust_internal_events_total, 1);
        assert_eq!(
            metrics.ffi_calls_total, 0,
            "Pen-internal ingress must incur ZERO FFI boundary calls"
        );

        bridge
            .on_close(PenCloseEvent {
                socket_id: "sock-pen-1".into(),
                generation: 1,
                code: 1000,
                reason: "done".into(),
                clean: true,
                refusal_reason: None,
                error: None,
            })
            .expect("on_close");

        // Second duplicate close on the same epoch is idempotent and does not emit duplicate event.
        bridge
            .on_close(PenCloseEvent {
                socket_id: "sock-pen-1".into(),
                generation: 1,
                code: 1000,
                reason: "duplicate".into(),
                clean: true,
                refusal_reason: None,
                error: None,
            })
            .expect("duplicate on_close");

        let batch = inner.drain_changes_internal(0).expect("drain");
        let close_events = batch
            .changes
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    super::super::types::FfiNativeClientChange::SocketStateChanged {
                        connected: false,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(close_events, 1, "duplicate close must be deduplicated");
    }
}
