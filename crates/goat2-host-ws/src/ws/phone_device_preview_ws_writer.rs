//! Non-blocking client writer and input-sequence helpers for paired-phone `/ws/device-stream`.
//!
//! Prioritizes small control frames (`screen`, `input`, `status`, `Pong`) and keeps only the
//! latest video frame in a 1-slot mailbox so slow mobile links drop stale intermediate frames
//! instead of blocking touches, keys, or live-access revocation.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message as AxumWsMsg, WebSocket};
use serde::Deserialize;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message as TungMsg;

use super::super::input::DeviceInputPlatform;
use super::super::ws_codec::{HeldInputState, is_release_frame, translate_upstream_binary};
use super::{
    UpstreamWs, WS_CLOSE_TIMEOUT, WS_WRITE_TIMEOUT, send_client_bounded, send_upstream_bounded,
};

pub(super) async fn flush_held_inputs(
    held: &mut HeldInputState,
    platform: DeviceInputPlatform,
    upstream_tx: &mut futures_util::stream::SplitSink<UpstreamWs, TungMsg>,
) {
    for frame in held.drain_release_frames(platform) {
        if !send_upstream_bounded(upstream_tx, frame, WS_CLOSE_TIMEOUT).await {
            break;
        }
    }
}

pub(super) async fn send_unauthorized_and_close(
    client_tx: &mut futures_util::stream::SplitSink<WebSocket, AxumWsMsg>,
    upstream_tx: &mut futures_util::stream::SplitSink<UpstreamWs, TungMsg>,
) {
    // Always close upstream first with a short bound so stalled mobile clients can never pin
    // loopback device sockets or exhaust `ws_slots`.
    let _ = send_upstream_bounded(upstream_tx, TungMsg::Close(None), WS_CLOSE_TIMEOUT).await;
    let _ = send_client_bounded(
        client_tx,
        AxumWsMsg::Text(r#"{"type":"unauthorized"}"#.into()),
        WS_CLOSE_TIMEOUT,
    )
    .await;
    let _ = send_client_bounded(
        client_tx,
        AxumWsMsg::Close(Some(CloseFrame {
            code: 1008,
            reason: "access_revoked".into(),
        })),
        WS_CLOSE_TIMEOUT,
    )
    .await;
}

pub(super) struct PendingInputSequence {
    pub(super) frames: VecDeque<TungMsg>,
    pub(super) gap: Duration,
    pub(super) started: bool,
    pub(super) next_at: Instant,
}

pub(super) async fn flush_pending_sequence_releases(
    pending: &mut Option<PendingInputSequence>,
    upstream_tx: &mut futures_util::stream::SplitSink<UpstreamWs, TungMsg>,
) {
    if let Some(seq) = pending.take()
        && seq.started
    {
        for owed in seq.frames.into_iter().filter(is_release_frame) {
            if !send_upstream_bounded(upstream_tx, owed, WS_CLOSE_TIMEOUT).await {
                break;
            }
        }
    }
}

pub(super) fn is_raw_image_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G']) || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

pub(super) fn is_text_video_frame(text: &str) -> bool {
    #[derive(Deserialize)]
    struct KindOnly<'a> {
        #[serde(rename = "type")]
        kind: &'a str,
    }
    serde_json::from_str::<KindOnly<'_>>(text).is_ok_and(|k| k.kind.eq_ignore_ascii_case("frame"))
}

pub(super) enum LatestDeviceFrame {
    BinaryImage(Vec<u8>),
    TextFrame(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientStopKind {
    None,
    Close,
    Unauthorized,
}

pub(super) struct DeviceStreamWriter {
    ctrl_tx: mpsc::Sender<AxumWsMsg>,
    latest_frame: Arc<Mutex<Option<LatestDeviceFrame>>>,
    frame_notify: Arc<Notify>,
    stop_tx: watch::Sender<ClientStopKind>,
    pub(super) done_rx: oneshot::Receiver<()>,
    handle: tokio::task::JoinHandle<()>,
}

impl DeviceStreamWriter {
    pub(super) fn spawn(
        mut client_tx: futures_util::stream::SplitSink<WebSocket, AxumWsMsg>,
        platform: DeviceInputPlatform,
    ) -> Self {
        let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<AxumWsMsg>(32);
        let latest_frame: Arc<Mutex<Option<LatestDeviceFrame>>> = Arc::new(Mutex::new(None));
        let frame_notify = Arc::new(Notify::new());
        let (stop_tx, mut stop_rx) = watch::channel(ClientStopKind::None);
        let (done_tx, done_rx) = oneshot::channel();
        let latest_bg = latest_frame.clone();
        let notify_bg = frame_notify.clone();
        let handle = tokio::spawn(async move {
            let mut stop_kind = ClientStopKind::None;
            loop {
                let pending_stop = *stop_rx.borrow_and_update();
                if pending_stop != ClientStopKind::None {
                    stop_kind = pending_stop;
                    break;
                }
                let next_msg = if let Ok(ctrl) = ctrl_rx.try_recv() {
                    Some(ctrl)
                } else if let Some(frame) =
                    latest_bg.lock().unwrap_or_else(|p| p.into_inner()).take()
                {
                    encode_latest_frame(platform, frame)
                } else {
                    tokio::select! {
                        biased;
                        changed = stop_rx.changed() => {
                            stop_kind = if changed.is_ok() {
                                *stop_rx.borrow_and_update()
                            } else {
                                ClientStopKind::Close
                            };
                            break;
                        }
                        ctrl = ctrl_rx.recv() => match ctrl {
                            Some(msg) => Some(msg),
                            None => break,
                        },
                        () = notify_bg.notified() => {
                            latest_bg
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .take()
                                .and_then(|f| encode_latest_frame(platform, f))
                        }
                    }
                };
                let Some(msg) = next_msg else { continue };
                let send_fut = send_client_bounded(&mut client_tx, msg, WS_WRITE_TIMEOUT);
                tokio::pin!(send_fut);
                let ok = tokio::select! {
                    biased;
                    changed = stop_rx.changed() => {
                        stop_kind = if changed.is_ok() {
                            *stop_rx.borrow_and_update()
                        } else {
                            ClientStopKind::Close
                        };
                        break;
                    }
                    ok = &mut send_fut => ok,
                };
                if !ok {
                    break;
                }
            }
            match stop_kind {
                ClientStopKind::Unauthorized => {
                    let _ = send_client_bounded(
                        &mut client_tx,
                        AxumWsMsg::Text(r#"{"type":"unauthorized"}"#.into()),
                        WS_CLOSE_TIMEOUT,
                    )
                    .await;
                    let _ = send_client_bounded(
                        &mut client_tx,
                        AxumWsMsg::Close(Some(CloseFrame {
                            code: 1008,
                            reason: "access_revoked".into(),
                        })),
                        WS_CLOSE_TIMEOUT,
                    )
                    .await;
                }
                ClientStopKind::Close => {
                    let _ = send_client_bounded(
                        &mut client_tx,
                        AxumWsMsg::Close(None),
                        WS_CLOSE_TIMEOUT,
                    )
                    .await;
                }
                ClientStopKind::None => {}
            }
            let _ = done_tx.send(());
        });
        Self {
            ctrl_tx,
            latest_frame,
            frame_notify,
            stop_tx,
            done_rx,
            handle,
        }
    }

    pub(super) fn try_send_ctrl(&self, msg: AxumWsMsg) -> bool {
        self.ctrl_tx.try_send(msg).is_ok()
    }

    pub(super) fn set_latest_frame(&self, frame: LatestDeviceFrame) {
        *self.latest_frame.lock().unwrap_or_else(|p| p.into_inner()) = Some(frame);
        self.frame_notify.notify_one();
    }

    pub(super) async fn finish(self, stop_kind: ClientStopKind) {
        let _ = self.stop_tx.send(stop_kind);
        let abort = self.handle.abort_handle();
        let wait = WS_CLOSE_TIMEOUT.saturating_mul(2) + Duration::from_millis(250);
        if tokio::time::timeout(wait, self.handle).await.is_err() {
            abort.abort();
        }
    }
}

fn encode_latest_frame(
    platform: DeviceInputPlatform,
    frame: LatestDeviceFrame,
) -> Option<AxumWsMsg> {
    match frame {
        LatestDeviceFrame::BinaryImage(bytes) => {
            let mut unused = false;
            translate_upstream_binary(platform, &bytes, false, &mut unused)
                .map(|out| AxumWsMsg::Text(out.into()))
        }
        LatestDeviceFrame::TextFrame(text) => Some(AxumWsMsg::Text(text.into())),
    }
}

pub(super) fn track_serve_emu_touch(held_touch: &mut Option<(f64, f64)>, validated_json: &str) {
    #[derive(Deserialize)]
    struct TouchMsg<'a> {
        #[serde(rename = "type")]
        kind: &'a str,
        action: Option<&'a str>,
        x: Option<f64>,
        y: Option<f64>,
    }
    if let Ok(msg) = serde_json::from_str::<TouchMsg<'_>>(validated_json)
        && msg.kind == "touch"
    {
        match (msg.action, msg.x, msg.y) {
            (Some("down" | "move"), Some(x), Some(y)) => *held_touch = Some((x, y)),
            (Some("up"), _, _) => *held_touch = None,
            _ => {}
        }
    }
}
