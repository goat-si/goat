//! Rust-internal `PenSocketListener` bridge eliminating Pen -> Swift/Kotlin -> Rust FFI ping-pong.
//!
//! When a socket is opened via [`super::NativeClientHandle::open_managed_socket`], this bridge
//! receives `on_open`, `on_text_frame`, `on_binary_frame`, and `on_close` directly on the
//! internal `"goat-pen-rs"` Tokio runtime and pipes them straight into `SupervisorHandle`,
//! `HostRpcClientHandle`, `ClientCoreEngine`, `WorkspaceHandle`, `ThreadSessionHandle`, SQLite
//! caches, and `StreamingMarkdownSession` without crossing the FFI boundary.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use crate::pen_transport_ffi::{PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener};
use crate::supervisor_ffi::FfiSupervisorCommand;

use super::pipeline::MegazordInner;

/// Internal Rust implementation of [`PenSocketListener`] holding a `Weak<MegazordInner>` so
/// dropping [`super::NativeClientHandle`] never leaks a reference cycle.
pub(crate) struct InternalPenSocketBridge {
    inner: Weak<MegazordInner>,
    environment_id: String,
    attachment_epoch: AtomicU64,
    now_ms: AtomicU64,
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
            now_ms: AtomicU64::new(initial_now_ms),
        }
    }

    fn next_ts_ms(&self) -> u64 {
        self.now_ms.fetch_add(1, Ordering::Relaxed)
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
        let now_ms = self.next_ts_ms();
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
        let now_ms = self.next_ts_ms();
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
            let now_ms = self.next_ts_ms();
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
        let now_ms = self.next_ts_ms();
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

/// Drain pending [`FfiSupervisorCommand`]s inside Rust and execute transport close/teardown
/// directives directly on [`crate::PenTransportManager`], returning remaining declarative commands
/// (e.g. `DialRoutes` / `SendKeepalive`) that need host transport parameters.
pub(crate) fn pump_supervisor_commands_internal(
    inner: &Arc<MegazordInner>,
    now_ms: u64,
) -> Result<Vec<FfiSupervisorCommand>, super::types::FfiNativeClientError> {
    let commands = inner.supervisor.take_commands().map_err(|e| {
        super::types::FfiNativeClientError::SubsystemFailed {
            subsystem: "supervisor".into(),
            reason: e.to_string(),
        }
    })?;
    let mut unhandled = Vec::new();
    for cmd in commands {
        match &cmd {
            FfiSupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => {
                let reason_text = format!("{reason:?}");
                let _ = inner
                    .pen
                    .close_socket(socket_id.clone(), 1000, reason_text.clone());
                if let Ok(snap) = inner.rpc.snapshot()
                    && let Some(attached) = snap
                        .attached_sockets
                        .iter()
                        .find(|s| s.environment_id == *environment_id && s.socket_id == *socket_id)
                {
                    let _ = inner.rpc.on_socket_closed(
                        environment_id.clone(),
                        socket_id.clone(),
                        attached.attachment_epoch,
                        Some(1000),
                    );
                }
                let _ = inner.on_socket_closed_internal(
                    environment_id,
                    socket_id,
                    0,
                    Some(1000),
                    reason_text,
                    now_ms,
                );
            }
            _ => unhandled.push(cmd),
        }
    }
    Ok(unhandled)
}
