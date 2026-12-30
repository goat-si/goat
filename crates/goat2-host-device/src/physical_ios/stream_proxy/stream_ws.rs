//! Cancel-safe upstream-to-client WebSocket video stream relay with keyframe-stall redial and
//! bounded backpressure draining.

use std::{
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::{Notify, watch};
use tokio_tungstenite::tungstenite::Message as UpMessage;

use super::super::stream_end::{StreamEnd, StreamReport, upstream_error_code};
use super::super::{Revocations, SidecarWsEndpoint};
use super::framing::{
    MAX_CONSECUTIVE_KEYFRAME_REDIALS, OutboundAction, STREAM_WS_CONNECT_TIMEOUT,
    STREAM_WS_DRAIN_TIMEOUT, STREAM_WS_KEYFRAME_STALL_TIMEOUT, STREAM_WS_PING_INTERVAL,
    STREAM_WS_PONG_TIMEOUT, STREAM_WS_UPSTREAM_PONG_TIMEOUT, StreamOutboundQueue, any_revoked,
    build_upstream_request, unwrap_pfws_video_frame,
};

pub(super) async fn stream_socket(
    socket: WebSocket,
    endpoint: SidecarWsEndpoint,
    ticket: Option<watch::Receiver<bool>>,
    revocations: &mut Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
) -> StreamReport {
    stream_socket_with_keyframe_timeout(
        socket,
        endpoint,
        ticket,
        revocations,
        media_revocations,
        STREAM_WS_KEYFRAME_STALL_TIMEOUT,
    )
    .await
}

fn abort_writer(
    queue: &Arc<StdMutex<StreamOutboundQueue>>,
    writer_abort_tx: &watch::Sender<bool>,
    notify: &Notify,
    writer_task: &tokio::task::JoinHandle<()>,
) {
    queue.lock().unwrap_or_else(|p| p.into_inner()).abort();
    let _ = writer_abort_tx.send(true);
    notify.notify_one();
    writer_task.abort();
}

pub(super) async fn stream_socket_with_keyframe_timeout(
    mut socket: WebSocket,
    endpoint: SidecarWsEndpoint,
    mut ticket: Option<watch::Receiver<bool>>,
    revocations: &mut Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
    keyframe_stall_timeout: Duration,
) -> StreamReport {
    let Some(req) = build_upstream_request(&endpoint) else {
        return StreamReport::new(StreamEnd::UpstreamConnectFailed);
    };
    let upstream = tokio::select! {
        biased;
        _ = any_revoked(revocations, media_revocations, &mut ticket) => {
            return StreamReport::new(StreamEnd::Revoked);
        }
        result = tokio::time::timeout(
            STREAM_WS_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(req, None, true),
        ) => match result {
            Ok(Ok((ws, _))) => ws,
            _ => {
                let err = json!({
                    "ok": false,
                    "code": "sidecar_unavailable",
                    "message": "Failed to connect to physical iOS video stream"
                });
                let _ = socket.send(Message::Text(err.to_string().into())).await;
                let _ = socket.send(Message::Close(None)).await;
                return StreamReport::new(StreamEnd::UpstreamConnectFailed);
            }
        },
    };
    let (mut up_tx, mut rx) = upstream.split();
    let (mut client_tx, mut client_rx) = socket.split();

    let queue = Arc::new(StdMutex::new(
        StreamOutboundQueue::new_awaiting_initial_keyframe(),
    ));
    let notify = Arc::new(Notify::new());
    let (writer_abort_tx, mut writer_abort_rx) = watch::channel(false);

    // Dedicated cancel-safe writer task: client_tx.send(msg) is never cancelled by incoming frames.
    let writer_queue = queue.clone();
    let writer_notify = notify.clone();
    let mut writer_task = tokio::spawn(async move {
        loop {
            let notified = writer_notify.notified();
            let action = writer_queue
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_next();
            match action {
                OutboundAction::Send(msg) => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => break,
                        res = client_tx.send(msg) => {
                            if res.is_err() {
                                break;
                            }
                        }
                    }
                }
                OutboundAction::Close => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => {}
                        _ = client_tx.send(Message::Close(None)) => {}
                    }
                    break;
                }
                OutboundAction::Abort => break,
                OutboundAction::Wait => {
                    tokio::select! {
                        biased;
                        _ = writer_abort_rx.changed() => break,
                        () = notified => {}
                    }
                }
            }
        }
    });

    let mut ping_timer = tokio::time::interval(STREAM_WS_PING_INTERVAL);
    ping_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_timer.tick().await;
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    let mut consecutive_keyframe_redials: u8 = 0;
    let mut report = StreamReport::new(StreamEnd::ClientClosed);

    let end = loop {
        let keyframe_deadline = queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .awaiting_keyframe_deadline(keyframe_stall_timeout);
        tokio::select! {
            biased;
            _ = any_revoked(revocations, media_revocations, &mut ticket) => {
                break StreamEnd::Revoked;
            }
            _ = &mut writer_task => return report,
            _ = async {
                if let Some(deadline) = pong_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => break StreamEnd::ClientPongTimeout,
            _ = async {
                if let Some(deadline) = keyframe_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                if consecutive_keyframe_redials >= MAX_CONSECUTIVE_KEYFRAME_REDIALS {
                    let err = json!({
                        "ok": false,
                        "code": "stream_stalled",
                        "message": "Physical iOS video stream stalled waiting for keyframe"
                    });
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_text(Message::Text(err.to_string().into()));
                    notify.notify_one();
                    break StreamEnd::KeyframeStalled;
                }
                consecutive_keyframe_redials = consecutive_keyframe_redials.saturating_add(1);
                report.redials = report.redials.saturating_add(1);
                // Viewer fell behind and dropped P-frames, and upstream did not emit a fresh IDR
                // in time. Re-dial upstream so agent-iphone immediately pushes cached VPS/SPS/PPS
                // + IDR without closing the browser WebSocket or burning its wsTicket.
                let close_ok = tokio::select! {
                    biased;
                    _ = any_revoked(revocations, media_revocations, &mut ticket) => false,
                    _ = tokio::time::timeout(
                        STREAM_WS_UPSTREAM_PONG_TIMEOUT,
                        up_tx.send(UpMessage::Close(None)),
                    ) => true,
                };
                if !close_ok {
                    break StreamEnd::Revoked;
                }
                let Some(redial_req) = build_upstream_request(&endpoint) else {
                    break StreamEnd::RedialFailed;
                };
                match tokio::select! {
                    biased;
                    _ = any_revoked(revocations, media_revocations, &mut ticket) => None,
                    res = tokio::time::timeout(
                        STREAM_WS_CONNECT_TIMEOUT,
                        tokio_tungstenite::connect_async_with_config(redial_req, None, true),
                    ) => Some(res),
                } {
                    None => break StreamEnd::Revoked,
                    Some(Ok(Ok((ws, _)))) => {
                        let (new_tx, new_rx) = ws.split();
                        up_tx = new_tx;
                        rx = new_rx;
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .reset_keyframe_wait();
                    }
                    Some(_) => break StreamEnd::RedialFailed,
                }
            }
            _ = ping_timer.tick() => {
                if pong_deadline.is_none() {
                    pong_deadline = Some(tokio::time::Instant::now() + STREAM_WS_PONG_TIMEOUT);
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_control(Message::Ping(b"goat2-hevc-keepalive".to_vec().into()));
                    notify.notify_one();
                }
            }
            msg = client_rx.next() => match msg {
                Some(Ok(Message::Pong(_))) => { pong_deadline = None; }
                Some(Ok(Message::Ping(p))) => {
                    queue
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push_control(Message::Pong(p));
                    notify.notify_one();
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break StreamEnd::ClientClosed,
                _ => {}
            },
            msg = rx.next() => {
                match msg {
                    Some(Ok(UpMessage::Binary(b))) => {
                        if let Some(payload) = unwrap_pfws_video_frame(b) {
                            let (queued, still_awaiting) = {
                                let mut q = queue.lock().unwrap_or_else(|p| p.into_inner());
                                let queued = q.push_video(payload);
                                (queued, q.awaiting_keyframe)
                            };
                            if queued {
                                report.frames = report.frames.saturating_add(1);
                                if !still_awaiting {
                                    consecutive_keyframe_redials = 0;
                                }
                                notify.notify_one();
                            }
                        }
                    }
                    Some(Ok(UpMessage::Text(t))) => {
                        report.code = upstream_error_code(&t).or(report.code);
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_text(Message::Text(t.to_string().into()));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Ping(b))) => {
                        // Answer upstream keepalive Ping directly so agent-iphone never drops the
                        // proxy socket for missed Pongs, racing revocations so teardown is immediate.
                        let pong_ok = tokio::select! {
                            biased;
                            _ = any_revoked(revocations, media_revocations, &mut ticket) => false,
                            _ = tokio::time::timeout(
                                STREAM_WS_UPSTREAM_PONG_TIMEOUT,
                                up_tx.send(UpMessage::Pong(b.clone())),
                            ) => true,
                        };
                        if !pong_ok {
                            break StreamEnd::Revoked;
                        }
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_control(Message::Ping(b));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Pong(b))) => {
                        queue
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push_control(Message::Pong(b));
                        notify.notify_one();
                    }
                    Some(Ok(UpMessage::Close(_))) | None => break StreamEnd::UpstreamClosed,
                    Some(Ok(UpMessage::Frame(_))) => continue,
                    Some(Err(_)) => break StreamEnd::UpstreamFailed,
                }
            }
        }
    };
    report.end = end;

    if end.drains() {
        queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .request_close();
        notify.notify_one();
        tokio::select! {
            biased;
            _ = any_revoked(revocations, media_revocations, &mut ticket) => {
                abort_writer(&queue, &writer_abort_tx, &notify, &writer_task);
            }
            _ = tokio::time::timeout(STREAM_WS_DRAIN_TIMEOUT, &mut writer_task) => {}
        }
    } else {
        abort_writer(&queue, &writer_abort_tx, &notify, &writer_task);
    }
    report
}
