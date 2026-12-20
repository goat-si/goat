//! Strict per-socket callback ordering (`CallbackOrderGate`) and non-blocking callback dispatch.
//!
//! Every `PenSocketListener` callback (`on_open`, `on_text_frame`, `on_binary_frame`, and async
//! `on_close`) executes on Tokio's bounded blocking pool (`MAX_CALLBACK_BLOCKING_THREADS`), never
//! on the 2 async I/O worker threads of `"goat-pen-rs"`. Each socket still awaits its own
//! callback before reading the next frame, guaranteeing strict per-socket FIFO ordering and
//! bounded backpressure with zero unbounded queues.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::error::redact_error_message;

use super::manager::{ManagerInner, SocketSlot};
use super::{PenCloseEvent, PenListenerError, PenPathKind};

#[derive(Default)]
pub(super) struct CallbackOrderGate {
    /// Count of currently executing non-terminal listener callbacks (`on_open`, `on_text_frame`,
    /// `on_binary_frame`). While > 0, any concurrent `finish_socket_once` defers `on_close` until
    /// the in-flight callback returns, ensuring strict ordering without holding locks across FFI.
    pub(super) in_flight: usize,
    /// Set to `true` once `finish_socket_once` has claimed terminal close. Once true, NO further
    /// `on_text_frame` or `on_binary_frame` callback may start.
    pub(super) terminal: bool,
    pub(super) deferred_close: Option<PenCloseEvent>,
}

pub(super) enum FrameDelivery {
    /// Callback ran and succeeded; socket remains open.
    Delivered,
    /// Socket is already terminal/closed (or a deferred `on_close` was delivered right after this
    /// frame returned); `reader_task` must exit immediately without firing further callbacks.
    Closed,
    /// Listener returned an error or panicked; `reader_task` must send `1011` and close.
    ListenerFailed(String),
}

pub(super) enum OpenDelivery {
    /// `on_open` completed without a concurrent terminal close.
    Completed(Result<(), String>),
    /// A concurrent cancel/close/shutdown fired during `on_open`; `on_close` has already been
    /// delivered after `on_open` returned, carrying the wire close code and reason to flush.
    ClosedDuringOpen { code: u16, reason: String },
}

/// RAII guard paired with an already-incremented `CallbackOrderGate::in_flight` slot (`on_open`).
/// Ensures `in_flight` is decremented and any `deferred_close` is delivered even if an unstarted
/// `spawn_blocking` closure is dropped during runtime teardown.
struct InFlightGuard {
    inner: Arc<ManagerInner>,
    slot: Arc<SocketSlot>,
    armed: bool,
}

impl InFlightGuard {
    fn new(inner: Arc<ManagerInner>, slot: Arc<SocketSlot>) -> Self {
        Self {
            inner,
            slot,
            armed: true,
        }
    }

    fn disarm_and_take_deferred(mut self) -> Option<PenCloseEvent> {
        self.armed = false;
        leave_callback_and_take_deferred(&self.slot)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            if let Some(close_ev) = leave_callback_and_take_deferred(&self.slot) {
                let _ =
                    invoke_listener_fallible(&self.inner, || self.slot.listener.on_close(close_ev));
            }
        }
    }
}

/// RAII guard ensuring terminal `on_close` is delivered exactly once even if an unstarted
/// `spawn_blocking` closure is dropped during runtime teardown.
struct CloseGuard {
    inner: Arc<ManagerInner>,
    slot: Arc<SocketSlot>,
    event: Option<PenCloseEvent>,
}

impl Drop for CloseGuard {
    fn drop(&mut self) {
        if let Some(ev) = self.event.take() {
            let _ = invoke_listener_fallible(&self.inner, || self.slot.listener.on_close(ev));
        }
    }
}

pub(super) fn invoke_listener_fallible<F>(inner: &ManagerInner, f: F) -> Result<(), String>
where
    F: FnOnce() -> Result<(), PenListenerError>,
{
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            inner.record_listener_failure(false);
            Err(redact_error_message(&e.to_string()))
        }
        Err(_) => {
            inner.record_listener_failure(true);
            Err("listener callback panicked".into())
        }
    }
}

/// Claim permission to invoke a non-terminal frame callback (`on_text_frame` / `on_binary_frame`).
/// Returns `false` if the socket is already terminal/closed so frames can NEVER fire after `on_close`.
pub(super) fn try_enter_frame_callback(slot: &SocketSlot) -> bool {
    let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
    if gate.terminal || slot.closed.load(Ordering::Acquire) {
        return false;
    }
    gate.in_flight += 1;
    true
}

/// Release an in-flight non-terminal callback and return any `on_close` deferred while it ran.
pub(super) fn leave_callback_and_take_deferred(slot: &SocketSlot) -> Option<PenCloseEvent> {
    let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
    gate.in_flight = gate.in_flight.saturating_sub(1);
    if gate.in_flight == 0 {
        gate.deferred_close.take()
    } else {
        None
    }
}

pub(super) fn deliver_frame_with_gate<F>(
    inner: &ManagerInner,
    slot: &SocketSlot,
    invoke: F,
) -> FrameDelivery
where
    F: FnOnce() -> Result<(), PenListenerError>,
{
    if !try_enter_frame_callback(slot) {
        return FrameDelivery::Closed;
    }
    let res = invoke_listener_fallible(inner, invoke);
    if let Some(close_ev) = leave_callback_and_take_deferred(slot) {
        let _ = invoke_listener_fallible(inner, || slot.listener.on_close(close_ev));
        return FrameDelivery::Closed;
    }
    match res {
        Ok(()) => FrameDelivery::Delivered,
        Err(err_msg) => FrameDelivery::ListenerFailed(err_msg),
    }
}

/// Deliver `on_open` off the 2-thread Tokio I/O runtime while maintaining `CallbackOrderGate`.
pub(super) async fn deliver_open_callback(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    path_kind: PenPathKind,
) -> OpenDelivery {
    let guard = InFlightGuard::new(Arc::clone(inner), Arc::clone(slot));
    let inner_c = Arc::clone(inner);
    let slot_c = Arc::clone(slot);
    match tokio::task::spawn_blocking(move || {
        let open_res = invoke_listener_fallible(&inner_c, || {
            slot_c
                .listener
                .on_open(slot_c.socket_id.clone(), slot_c.generation, path_kind)
        });
        if let Some(close_ev) = guard.disarm_and_take_deferred() {
            let code = close_ev.code;
            let reason = close_ev.reason.clone();
            let _ = invoke_listener_fallible(&inner_c, || slot_c.listener.on_close(close_ev));
            return OpenDelivery::ClosedDuringOpen { code, reason };
        }
        OpenDelivery::Completed(open_res)
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => OpenDelivery::ClosedDuringOpen {
            code: 1001,
            reason: "transport shutdown".into(),
        },
    }
}

/// Deliver `on_text_frame` off the 2-thread Tokio I/O runtime with strict per-socket ordering.
pub(super) async fn deliver_text_frame_callback(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    text: String,
) -> FrameDelivery {
    let inner_c = Arc::clone(inner);
    let slot_c = Arc::clone(slot);
    match tokio::task::spawn_blocking(move || {
        deliver_frame_with_gate(&inner_c, &slot_c, || {
            slot_c
                .listener
                .on_text_frame(slot_c.socket_id.clone(), slot_c.generation, text)
        })
    })
    .await
    {
        Ok(delivery) => delivery,
        Err(_) => FrameDelivery::Closed,
    }
}

/// Deliver `on_binary_frame` off the 2-thread Tokio I/O runtime with strict per-socket ordering.
pub(super) async fn deliver_binary_frame_callback(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    bytes: Vec<u8>,
) -> FrameDelivery {
    let inner_c = Arc::clone(inner);
    let slot_c = Arc::clone(slot);
    match tokio::task::spawn_blocking(move || {
        deliver_frame_with_gate(&inner_c, &slot_c, || {
            slot_c
                .listener
                .on_binary_frame(slot_c.socket_id.clone(), slot_c.generation, bytes)
        })
    })
    .await
    {
        Ok(delivery) => delivery,
        Err(_) => FrameDelivery::Closed,
    }
}

/// Deliver terminal `on_close` off the 2-thread Tokio I/O runtime, guaranteeing delivery on drop.
pub(super) async fn deliver_close_callback(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    event: PenCloseEvent,
) {
    let mut guard = CloseGuard {
        inner: Arc::clone(inner),
        slot: Arc::clone(slot),
        event: Some(event),
    };
    let _ = tokio::task::spawn_blocking(move || {
        if let Some(ev) = guard.event.take() {
            let _ = invoke_listener_fallible(&guard.inner, || guard.slot.listener.on_close(ev));
        }
    })
    .await;
}
