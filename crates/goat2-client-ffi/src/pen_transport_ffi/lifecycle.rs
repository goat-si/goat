//! Socket dial, inner WebSocket reader/writer loop, failback, and terminal close lifecycle.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::StreamExt;
use goat2_mobile_transport::pen::client::{
    BUSY_MESSAGE, DEFAULT_WRITE_TIMEOUT, DialLegs, InboundBinaryOutcome, InboundBinaryProcessor,
    OutboundWsFrame, PassThroughBinaryProcessor, PenClientError, PenDialOptions, PenDialed,
    dial_pen_session_cached_over, dial_session_over, listed_session, refresh_direct_addrs,
    send_inner_ws_message, splice_pen_stream,
};
use goat2_mobile_transport::pen::failback::{
    FailbackWatch, MoveFn, REDIAL_CLOSE_CODE, REDIAL_REASON,
};
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::pen::pathrace::path_generation;
use goat2_mobile_transport::pen::wire::close_code;
use goat2_mobile_transport::svc::http_pool::close_idle_everywhere;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::error::redact_error_message;

use super::callback_dispatch::{
    FrameDelivery, OpenDelivery, deliver_binary_frame_callback, deliver_close_callback,
    deliver_open_callback, deliver_text_frame_callback, invoke_listener_fallible,
};
use super::direct_hints::CachedDial;
use super::manager::{ManagerInner, SlotPhase, SocketSlot};
use super::progress::upgrade_counted;
use super::terminal_binary::{decode_inbound_binary_frame, observe_socket_text_grant};
use super::{CLOSE_FLUSH_TIMEOUT, PenCloseEvent, PenPathKind};

pub(super) async fn wait_watch_true(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

/// Atomically claim terminal close for `slot`, update manager counters, and either return the
/// `PenCloseEvent` to deliver now (`in_flight == 0`) or defer it behind the in-flight callback.
// discipline-allow: suppression-reason terminal close carries wire code, reason, clean flag, refusal, and error
#[allow(clippy::too_many_arguments)]
fn claim_socket_close(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    code: u16,
    reason: String,
    clean: bool,
    refusal_reason: Option<String>,
    error: Option<String>,
) -> Option<PenCloseEvent> {
    if slot.closed.swap(true, Ordering::AcqRel) {
        return None;
    }
    // A cause claimed before this finish (under the same lock the claim checked closed with) wins over the
    // caller's: a cancel, an app close, a shutdown or the reader racing a failback move still report 4000.
    let claimed = slot
        .terminal
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (code, reason, clean, refusal_reason, error) = match claimed {
        Some((code, reason)) => (code, reason, false, None, None),
        None => (
            code,
            redact_error_message(&reason),
            clean,
            refusal_reason,
            error.map(|e| redact_error_message(&e)),
        ),
    };
    slot.trigger_cancel();
    slot.outbound.close_now();

    let prev_phase = {
        let mut phase_guard = slot.phase.lock().unwrap_or_else(|e| e.into_inner());
        let prev = *phase_guard;
        *phase_guard = SlotPhase::Closed;
        prev
    };

    {
        let mut guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed = match guard.slots.get(&slot.socket_id) {
            Some(existing) if Arc::ptr_eq(existing, slot) => {
                guard.slots.remove(&slot.socket_id);
                true
            }
            _ => false,
        };
        if removed {
            match prev_phase {
                SlotPhase::Pending => {
                    guard.pending_opens = guard.pending_opens.saturating_sub(1);
                }
                SlotPhase::Active => {
                    guard.active_sockets = guard.active_sockets.saturating_sub(1);
                }
                SlotPhase::Closed => {}
            }
            guard.total_closed += 1;
        }
    }

    let event = PenCloseEvent {
        socket_id: slot.socket_id.clone(),
        generation: slot.generation,
        code,
        reason,
        clean,
        refusal_reason,
        error,
    };
    // Serialize terminal `on_close` strictly after any in-progress `on_open` or frame callback,
    // and mark the gate terminal so no future `on_text_frame` / `on_binary_frame` can EVER fire
    // after `on_close` — without ever holding a lock across a foreign callback.
    let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
    gate.terminal = true;
    if gate.in_flight > 0 {
        gate.deferred_close = Some(event);
        None
    } else {
        Some(event)
    }
}

// discipline-allow: suppression-reason terminal close carries wire code, reason, clean flag, refusal, and error
#[allow(clippy::too_many_arguments)]
pub(super) fn finish_socket_once(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    code: u16,
    reason: String,
    clean: bool,
    refusal_reason: Option<String>,
    error: Option<String>,
) {
    if let Some(event) = claim_socket_close(inner, slot, code, reason, clean, refusal_reason, error)
    {
        let _ = invoke_listener_fallible(inner, || slot.listener.on_close(event));
    }
}

// discipline-allow: suppression-reason terminal close carries wire code, reason, clean flag, refusal, and error
#[allow(clippy::too_many_arguments)]
pub(super) async fn finish_socket_once_async(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    code: u16,
    reason: String,
    clean: bool,
    refusal_reason: Option<String>,
    error: Option<String>,
) {
    if let Some(event) = claim_socket_close(inner, slot, code, reason, clean, refusal_reason, error)
    {
        deliver_close_callback(inner, slot, event).await;
    }
}

pub(super) async fn run_socket_lifecycle(
    inner: Arc<ManagerInner>,
    slot: Arc<SocketSlot>,
    dial_opts: PenDialOptions,
    identity: PenIdentity,
    epoch: (u64, u64),
    mut shared: Option<CachedDial>,
) {
    let deadline_start = std::time::Instant::now();
    if let Some(dial) = &mut shared {
        dial.snapshot(&inner.direct_cache).await;
    }
    // The socket needs a phone slot of its own: this key's idle HTTP sessions at the node give theirs back first (Go
    // `tunnelPool.closeIdleForNode`, `socket.go:293`), bounded, and never past a cancellation of the open.
    {
        let mut cancel_rx = slot.cancel_rx.clone();
        let phone_key = identity.noise_pub_b64();
        tokio::select! {
            biased;
            _ = wait_watch_true(&mut cancel_rx) => {}
            _ = close_idle_everywhere(&phone_key, &dial_opts.node_id) => {}
        }
    }
    let dial_res = match &shared {
        Some(dial) => {
            dial_session_over(
                &dial_opts,
                &listed_session(&dial_opts),
                &identity,
                &inner.winners,
                &dial.hints,
                &slot.cancel,
                &slot.canceled_flag,
                DialLegs {
                    tunnels: Some(&inner.tunnels),
                    live: Some(slot_live(&slot)),
                },
            )
            .await
        }
        // Without a hint store the in-memory cache already dropped the raced endpoints.
        None => dial_pen_session_cached_over(
            &dial_opts,
            &identity,
            &inner.winners,
            Some(&inner.direct_cache),
            &slot.cancel,
            &slot.canceled_flag,
            DialLegs {
                tunnels: Some(&inner.tunnels),
                live: Some(slot_live(&slot)),
            },
        )
        .await
        .map(|dialed| PenDialed {
            raced: Vec::new(),
            ..dialed
        }),
    };

    let PenDialed {
        link: outer_link,
        session,
        path: winning_path,
        relay: winning_relay,
        primary: primary_relay,
        raced,
        generation: dial_generation,
    } = match dial_res {
        Ok(ok) => ok,
        Err(err) => {
            let (code, refusal_reason, reason) = map_client_error(&err);
            if code == close_code::NOT_ADMITTED && refusal_reason.as_deref() != Some("unregistered")
            {
                match shared.take() {
                    Some(dial) => {
                        dial.report_refusal(&inner.direct_cache);
                    }
                    None => inner.direct_cache.forget_node(&dial_opts.node_id),
                }
            }
            finish_socket_once_async(
                &inner,
                &slot,
                code,
                reason.clone(),
                false,
                refusal_reason,
                Some(reason),
            )
            .await;
            return;
        }
    };

    if slot.closed.load(Ordering::Acquire) {
        return;
    }

    slot.inbound.opened(outer_link.stats());
    slot.inbound.follow_work(&dial_opts.ws_path);
    let (duplex, mut outer_close_rx) = splice_pen_stream(outer_link, session);
    let upgrade_timeout = dial_opts
        .timeout
        .saturating_sub(deadline_start.elapsed())
        .max(Duration::from_millis(250));
    let ws = match upgrade_counted(
        duplex,
        &slot,
        &dial_opts.node_id,
        &dial_opts.ws_path,
        upgrade_timeout,
    )
    .await
    {
        Ok(ws) => ws,
        Err(err) => {
            // A confirmed session the node or relay closed (a 4429 when the phone's slots filled meanwhile) fails the
            // upgrade with a stream error: report the close the splice saw instead.
            let err = match err {
                PenClientError::Canceled | PenClientError::Timeout => err,
                other => match tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut outer_close_rx).await
                {
                    Ok(Ok(Some(code))) if is_relay_answer(code) => relay_answer_error(code),
                    _ => other,
                },
            };
            let (code, refusal_reason, reason) = map_client_error(&err);
            finish_socket_once_async(
                &inner,
                &slot,
                code,
                reason.clone(),
                false,
                refusal_reason,
                Some(reason),
            )
            .await;
            return;
        }
    };

    if slot.closed.load(Ordering::Acquire) {
        return;
    }

    let dial_opts_node_id = dial_opts.node_id.clone();
    let cache = Arc::clone(&inner.direct_cache);
    let winners = inner.winners.clone();
    match shared.take() {
        // A race from before a network path change teaches the hint store nothing about the new path.
        Some(_) if dial_generation != path_generation() => {}
        Some(dial) => {
            tokio::spawn(dial.report_session(
                cache,
                dial_opts,
                identity,
                winning_path,
                raced,
                winners,
            ));
        }
        None => {
            tokio::spawn(async move {
                refresh_direct_addrs(
                    &cache,
                    epoch,
                    &dial_opts,
                    &identity,
                    winning_path,
                    &winners,
                    dial_generation,
                )
                .await;
            });
        }
    }
    let path_kind: PenPathKind = winning_path.into();
    *slot.path_kind.lock().unwrap_or_else(|e| e.into_inner()) = path_kind;
    *slot.relay.lock().unwrap_or_else(|e| e.into_inner()) = winning_relay.clone();

    // Transition Pending -> Active and arm `in_flight += 1` BEFORE releasing locks so a
    // concurrent `cancel_open`/`shutdown` can NEVER deliver `on_close` before `on_open`.
    enum ActivateOutcome {
        Activated,
        Poisoned,
        Shutdown,
        Skip,
    }
    let outcome = {
        match inner.checked_state() {
            Err(_) => ActivateOutcome::Poisoned,
            Ok(mut guard) => {
                if guard.shutdown || slot.closed.load(Ordering::Acquire) {
                    ActivateOutcome::Shutdown
                } else {
                    let mut phase_guard = slot.phase.lock().unwrap_or_else(|e| e.into_inner());
                    if *phase_guard != SlotPhase::Pending {
                        ActivateOutcome::Skip
                    } else {
                        let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
                        if gate.terminal || slot.closed.load(Ordering::Acquire) {
                            ActivateOutcome::Skip
                        } else {
                            gate.in_flight += 1;
                            *phase_guard = SlotPhase::Active;
                            guard.pending_opens = guard.pending_opens.saturating_sub(1);
                            guard.active_sockets += 1;
                            guard.total_opened += 1;
                            ActivateOutcome::Activated
                        }
                    }
                }
            }
        }
    };
    match outcome {
        ActivateOutcome::Activated => {}
        ActivateOutcome::Skip => return,
        ActivateOutcome::Poisoned => {
            finish_socket_once_async(
                &inner,
                &slot,
                1011,
                "transport state poisoned".into(),
                false,
                None,
                None,
            )
            .await;
            return;
        }
        ActivateOutcome::Shutdown => {
            finish_socket_once_async(
                &inner,
                &slot,
                1001,
                "transport shutdown".into(),
                false,
                None,
                None,
            )
            .await;
            return;
        }
    }

    // Invoke `on_open` outside all locks (and off Tokio I/O workers).
    match deliver_open_callback(&inner, &slot, path_kind).await {
        OpenDelivery::ClosedDuringOpen { code, reason } => {
            let (mut sink, _stream) = ws.split();
            let _ = send_inner_ws_message(
                &mut sink,
                WsMessage::Close(Some(CloseFrame {
                    code: CloseCode::from(code),
                    reason: reason.into(),
                })),
                CLOSE_FLUSH_TIMEOUT,
            )
            .await;
            return;
        }
        OpenDelivery::Completed(Err(err_msg)) => {
            let (mut sink, _stream) = ws.split();
            let _ = send_inner_ws_message(
                &mut sink,
                WsMessage::Close(Some(CloseFrame {
                    code: CloseCode::Error,
                    reason: "listener failure".into(),
                })),
                CLOSE_FLUSH_TIMEOUT,
            )
            .await;
            finish_socket_once_async(
                &inner,
                &slot,
                1011,
                "listener failure".into(),
                false,
                None,
                Some(err_msg),
            )
            .await;
            return;
        }
        OpenDelivery::Completed(Ok(())) => {}
    }

    // A socket on a relay other than the node's primary is watched until it ends (the watch drops with this
    // task); a move closes it 4000 so the app dials again and lands on the primary.
    let _failback: Option<FailbackWatch> = match (&winning_relay, &primary_relay) {
        (Some(used), Some(primary)) => inner.failback.watch(
            &tokio::runtime::Handle::current(),
            &dial_opts_node_id,
            primary,
            used,
            redial_on_move(&slot),
        ),
        _ => None,
    };

    run_active_ws_session(inner, slot, ws, Some(outer_close_rx)).await;
}

/// Drive an upgraded active WebSocket stream's writer + reader loops until close, cancel, or
/// failback redial, preserving strict per-socket frame ordering and single terminal `on_close`.
pub(super) async fn run_active_ws_session<S>(
    inner: Arc<ManagerInner>,
    slot: Arc<SocketSlot>,
    ws: WebSocketStream<S>,
    mut outer_close_rx: Option<oneshot::Receiver<Option<u16>>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut ws_sink, mut ws_stream) = ws.split();
    let outbound = Arc::clone(&slot.outbound);
    let (close_tx, mut close_rx) = watch::channel(false);

    // Writer loop: drains BoundedOutboundQueue with DEFAULT_WRITE_TIMEOUT (15s).
    let writer_task = async move {
        loop {
            let Some(frame) = outbound.pop().await else {
                return (close_code::NORMAL, String::new(), true, None);
            };
            match frame {
                OutboundWsFrame::Text(t) => {
                    if let Err(e) = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Text(t.into()),
                        DEFAULT_WRITE_TIMEOUT,
                    )
                    .await
                    {
                        let _ = close_tx.send(true);
                        let msg = redact_error_message(&e.to_string());
                        return (close_code::ABNORMAL, msg.clone(), false, Some(msg));
                    }
                }
                OutboundWsFrame::Binary(b) => {
                    if let Err(e) = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Binary(b.into()),
                        DEFAULT_WRITE_TIMEOUT,
                    )
                    .await
                    {
                        let _ = close_tx.send(true);
                        let msg = redact_error_message(&e.to_string());
                        return (close_code::ABNORMAL, msg.clone(), false, Some(msg));
                    }
                }
                OutboundWsFrame::Close { code, reason } => {
                    let frame = CloseFrame {
                        code: CloseCode::from(code),
                        reason: reason.clone().into(),
                    };
                    let _ = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Close(Some(frame)),
                        CLOSE_FLUSH_TIMEOUT,
                    )
                    .await;
                    let _ = close_tx.send(true);
                    return (code, reason, code == close_code::NORMAL, None);
                }
            }
        }
    };

    // Reader loop: observes per-socket binary grants synchronously before reading the next frame.
    // Level-triggered cancellation + strict terminal gate guarantee zero lost wakeups and zero
    // frames delivered after `on_close`.
    let inner_r = Arc::clone(&inner);
    let slot_r = Arc::clone(&slot);
    let mut reader_cancel_rx = slot.cancel_rx.clone();
    let reader_task = async move {
        loop {
            let next = tokio::select! {
                biased;
                _ = wait_watch_true(&mut reader_cancel_rx) => return None,
                _ = wait_watch_true(&mut close_rx) => return None,
                msg = ws_stream.next() => msg,
            };
            let Some(item) = next else {
                return Some((close_code::NORMAL, String::new(), true, None));
            };
            let msg = match item {
                Ok(m) => m,
                Err(e) => {
                    let msg = redact_error_message(&e.to_string());
                    return Some((close_code::ABNORMAL, msg.clone(), false, Some(msg)));
                }
            };
            match msg {
                WsMessage::Text(text_utf8) => {
                    let text = text_utf8.to_string();
                    inner_r.total_text_frames_in.fetch_add(1, Ordering::Relaxed);
                    slot_r.inbound.frame_completed();
                    // Apply any `transport_negotiated` grant synchronously BEFORE reading the next frame.
                    {
                        let mut neg = slot_r.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                        let mut term = slot_r
                            .terminal_binary
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        observe_socket_text_grant(&mut neg, &mut term, &text);
                    }
                    slot_r.inbound.observe_pong(&text);
                    slot_r.inbound.observe_answer(&text);
                    match deliver_text_frame_callback(&inner_r, &slot_r, text).await {
                        FrameDelivery::Delivered => {}
                        FrameDelivery::Closed => return None,
                        FrameDelivery::ListenerFailed(err_msg) => {
                            let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                code: 1011,
                                reason: "listener failure".into(),
                            });
                            return Some((1011, "listener failure".into(), false, Some(err_msg)));
                        }
                    }
                }
                WsMessage::Binary(bin) => {
                    inner_r
                        .total_binary_frames_in
                        .fetch_add(1, Ordering::Relaxed);
                    slot_r.inbound.frame_completed();
                    let default_proc = PassThroughBinaryProcessor;
                    let proc_ref: &dyn InboundBinaryProcessor =
                        inner_r.binary_processor.as_deref().unwrap_or(&default_proc);
                    let (outcome, ack_frame) = {
                        let mut neg = slot_r.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                        let term = slot_r
                            .terminal_binary
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        decode_inbound_binary_frame(
                            &mut neg,
                            &term,
                            &slot_r.socket_id,
                            slot_r.is_speech,
                            slot_r.is_device_stream,
                            &bin,
                            proc_ref,
                        )
                    };
                    if let Some(ack_bytes) = ack_frame
                        && let Err(e) = slot_r.outbound.try_push(OutboundWsFrame::Binary(ack_bytes))
                    {
                        let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                            code: 1011,
                            reason: "s2 ack queue full".into(),
                        });
                        return Some((
                            1011,
                            "s2 ack queue full".into(),
                            false,
                            Some(redact_error_message(&e.to_string())),
                        ));
                    }
                    match outcome {
                        InboundBinaryOutcome::DecodedText(text) => {
                            slot_r.inbound.observe_pong(&text);
                            slot_r.inbound.observe_answer(&text);
                            match deliver_text_frame_callback(&inner_r, &slot_r, text).await {
                                FrameDelivery::Delivered => {}
                                FrameDelivery::Closed => return None,
                                FrameDelivery::ListenerFailed(err_msg) => {
                                    let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                        code: 1011,
                                        reason: "listener failure".into(),
                                    });
                                    return Some((
                                        1011,
                                        "listener failure".into(),
                                        false,
                                        Some(err_msg),
                                    ));
                                }
                            }
                        }
                        InboundBinaryOutcome::PassThroughBinary(bytes) => {
                            match deliver_binary_frame_callback(&inner_r, &slot_r, bytes).await {
                                FrameDelivery::Delivered => {}
                                FrameDelivery::Closed => return None,
                                FrameDelivery::ListenerFailed(err_msg) => {
                                    let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                        code: 1011,
                                        reason: "listener failure".into(),
                                    });
                                    return Some((
                                        1011,
                                        "listener failure".into(),
                                        false,
                                        Some(err_msg),
                                    ));
                                }
                            }
                        }
                        InboundBinaryOutcome::Reject { close_code, reason } => {
                            let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                code: close_code,
                                reason: reason.clone(),
                            });
                            return Some((close_code, reason.clone(), false, Some(reason)));
                        }
                    }
                }
                WsMessage::Close(frame) => {
                    let (code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (close_code::NORMAL, String::new()),
                    };
                    let clean = code == close_code::NORMAL;
                    return Some((code, reason, clean, None));
                }
                WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
            }
        }
    };

    tokio::pin!(writer_task);
    let mut redial_rx = slot.redial_rx.clone();
    let (code, reason, clean, error) = tokio::select! {
        // A failback move claimed the socket: its Close(4000) is queued ahead of everything; give the writer a
        // bounded moment to send it (it may be stuck in a write) and end with 4000 whatever the reader sees.
        () = wait_watch_true(&mut redial_rx) => {
            let _ = tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut writer_task).await;
            (REDIAL_CLOSE_CODE, REDIAL_REASON.to_owned(), false, None)
        }
        r = reader_task => {
            // Drain any terminal Close frame (e.g. 1003 or 1011) queued by reader_task so the
            // peer receives the protocol/listener error close frame before the socket drops.
            slot.outbound.close_now();
            let _ = tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut writer_task).await;
            match r {
                Some(res) => res,
                None => (close_code::NORMAL, String::new(), true, None),
            }
        }
        w = &mut writer_task => w,
    };

    // If outer link closed with a Pen-specific close code (e.g. 4400/4408) while inner WS saw
    // EOF/1006, surface the outer close code cleanly.
    let final_code = if code == close_code::ABNORMAL {
        if let Some(rx) = outer_close_rx.as_mut()
            && let Ok(Some(outer_code)) = rx.try_recv()
        {
            outer_code
        } else {
            code
        }
    } else {
        code
    };

    finish_socket_once_async(&inner, &slot, final_code, reason, clean, None, error).await;
}

/// The failback move of one socket: claim its terminal outcome with Close(4000) unless it already ended or is
/// closing for another reason (an earlier close wins), then wake its lifecycle task. The slot is held weakly, so a
/// later socket reusing the id is never touched.
pub(super) fn redial_on_move(slot: &Arc<SocketSlot>) -> MoveFn {
    let weak = Arc::downgrade(slot);
    Box::new(move || {
        let Some(slot) = weak.upgrade() else {
            return false;
        };
        {
            // Claim under the terminal lock: a finish that already swapped closed wins (no move); a finish that
            // swaps it after this check reads the claim and reports 4000. A Close already queued (an app close)
            // makes the push fail, so an earlier close wins too.
            let mut terminal = slot.terminal.lock().unwrap_or_else(|e| e.into_inner());
            if terminal.is_some() || slot.closed.load(Ordering::Acquire) {
                return false;
            }
            if slot
                .outbound
                .try_push(OutboundWsFrame::Close {
                    code: REDIAL_CLOSE_CODE,
                    reason: REDIAL_REASON.into(),
                })
                .is_err()
            {
                return false;
            }
            *terminal = Some((REDIAL_CLOSE_CODE, REDIAL_REASON.into()));
        }
        let _ = slot.redial_tx.send(true);
        true
    })
}

/// Close codes a relay session ends with that answer for the node or the relay (never sent on a direct path, whose
/// closes the transport reads as 1006).
fn is_relay_answer(code: u16) -> bool {
    matches!(
        code,
        close_code::CAPS | close_code::OFFLINE | close_code::OVER_CAP | close_code::REPLACED
    )
}

fn relay_answer_error(code: u16) -> PenClientError {
    match code {
        close_code::OFFLINE => PenClientError::Offline,
        close_code::OVER_CAP => PenClientError::OverCap,
        close_code::CAPS => PenClientError::Closed {
            code,
            reason: BUSY_MESSAGE.into(),
        },
        other => PenClientError::Closed {
            code: other,
            reason: format!("closed {other}"),
        },
    }
}

/// The open's cancel flag as an owned reading for the dial's socket writers (true while the open runs).
fn slot_live(slot: &Arc<SocketSlot>) -> goat2_mobile_transport::svc::tunnel_v2::WriteGate {
    let canceled = Arc::clone(&slot.canceled_flag);
    Arc::new(move || !canceled.load(Ordering::Acquire))
}

fn map_client_error(err: &PenClientError) -> (u16, Option<String>, String) {
    match err {
        PenClientError::Refused {
            code,
            authenticated_reason,
            ..
        } => {
            let msg = match authenticated_reason.as_deref() {
                Some(r) => format!("refused ({code}): {r}"),
                None => format!("refused ({code})"),
            };
            (*code, authenticated_reason.clone(), msg)
        }
        // Never forward untrusted relay close reason text into `reason`/`error`.
        PenClientError::Closed {
            code: close_code::CAPS,
            ..
        } => (close_code::CAPS, None, BUSY_MESSAGE.into()),
        PenClientError::Closed { code, .. } => (*code, None, format!("closed ({code})")),
        PenClientError::OverCap => (close_code::OVER_CAP, None, "over cap (4430)".into()),
        PenClientError::Offline => (close_code::OFFLINE, None, "node offline (4404)".into()),
        PenClientError::RelayAuth(_) => (
            close_code::RELAY_AUTH,
            None,
            "relay auth refused (4403)".into(),
        ),
        PenClientError::Timeout => (close_code::TIMEOUT, None, "pen open timed out".into()),
        PenClientError::Canceled => (close_code::NORMAL, None, "canceled".into()),
        other => (
            other.close_code().unwrap_or(close_code::ABNORMAL),
            None,
            redact_error_message(&other.to_string()),
        ),
    }
}
