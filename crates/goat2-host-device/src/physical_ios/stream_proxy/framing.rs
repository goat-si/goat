//! Binary framing (`PFWS` v1 / `GHEV` WebCodecs), bounded outbound queue, upstream request
//! construction, and combined revocation helpers for the physical iOS WebSocket proxy.

use std::{collections::VecDeque, time::Duration};

use axum::{extract::ws::Message, http::header::AUTHORIZATION};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::super::{Revocations, SidecarWsEndpoint, hevc};

pub(super) const STREAM_WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const STREAM_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const STREAM_WS_PONG_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const STREAM_WS_UPSTREAM_PONG_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const STREAM_WS_KEYFRAME_STALL_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const STREAM_WS_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const STREAM_WS_MAX_QUEUED_FRAMES: usize = 24;
pub(super) const STREAM_WS_MAX_CONTROL_FRAMES: usize = 32;
pub(super) const STREAM_WS_MAX_TEXT_FRAMES: usize = 64;
pub(super) const PFWS_MAGIC: &[u8; 4] = b"PFWS";
pub(super) const PFWS_VERSION: u8 = 1;
pub(super) const PFWS_HEADER_LEN: usize = 16;
pub(super) const MAX_CONSECUTIVE_KEYFRAME_REDIALS: u8 = 3;

pub(super) async fn ticket_revoked(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(rx) => {
            if !*rx.borrow() {
                let _ = rx.changed().await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

pub(super) async fn media_revoked(rx: &mut Option<watch::Receiver<u64>>) {
    match rx {
        Some(rx) => {
            let _ = rx.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}

/// Resolves as soon as any device/service revocation, media revocation, or ticket revocation fires.
/// Cancel-safe for use inside `tokio::select!` loops.
pub(super) async fn any_revoked(
    revocations: &mut Revocations,
    media_revocations: &mut Option<watch::Receiver<u64>>,
    ticket: &mut Option<watch::Receiver<bool>>,
) {
    tokio::select! {
        biased;
        _ = revocations.changed() => {}
        _ = media_revoked(media_revocations) => {}
        _ = ticket_revoked(ticket) => {}
    }
}

/// Strips the 16-byte `PFWS` v1 binary envelope (`magic[4] | version[1] | flags[1] | reserved[2] |
/// control_epoch[8]`) prefixed by the sidecar `/stream` socket before `GHEV` payloads.
/// Raw non-`PFWS` frames pass through unchanged; truncated or unsupported `PFWS` frames are dropped.
pub(super) fn unwrap_pfws_video_frame(bytes: axum::body::Bytes) -> Option<axum::body::Bytes> {
    if bytes.starts_with(PFWS_MAGIC) {
        if bytes.len() > PFWS_HEADER_LEN && bytes[4] == PFWS_VERSION {
            Some(bytes.slice(PFWS_HEADER_LEN..))
        } else {
            None
        }
    } else {
        Some(bytes)
    }
}

pub(super) fn is_ghev_frame_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && bytes[..4] == hevc::WEBCODECS_MAGIC && bytes[4] == hevc::WEBCODECS_VERSION
}

pub(super) fn is_ghev_keyframe_bytes(bytes: &[u8]) -> bool {
    is_ghev_frame_bytes(bytes) && (bytes[5] & hevc::WEBCODECS_FLAG_KEYFRAME) != 0
}

pub(super) fn is_ghev_param_sets_only_bytes(bytes: &[u8]) -> bool {
    is_ghev_frame_bytes(bytes)
        && (bytes[5] & hevc::WEBCODECS_FLAG_KEYFRAME) == 0
        && (bytes[5] & hevc::WEBCODECS_FLAG_HAS_PARAM_SETS) != 0
}

pub(super) fn is_ghev_discontinuity_bytes(bytes: &[u8]) -> bool {
    is_ghev_frame_bytes(bytes) && (bytes[5] & hevc::WEBCODECS_FLAG_DISCONTINUITY) != 0
}

#[derive(Debug)]
pub(super) enum OutboundAction {
    Send(Message),
    Close,
    Wait,
    Abort,
}

#[derive(Default)]
pub(super) struct StreamOutboundQueue {
    pub(super) control: VecDeque<Message>,
    pub(super) text: VecDeque<Message>,
    pub(super) video: VecDeque<Message>,
    pub(super) awaiting_keyframe: bool,
    awaiting_keyframe_since: Option<tokio::time::Instant>,
    close_after_drain: bool,
    aborted: bool,
}

impl StreamOutboundQueue {
    pub(super) fn new_awaiting_initial_keyframe() -> Self {
        Self {
            awaiting_keyframe: true,
            awaiting_keyframe_since: Some(tokio::time::Instant::now()),
            ..Self::default()
        }
    }

    pub(super) fn push_control(&mut self, msg: Message) {
        if self.control.len() >= STREAM_WS_MAX_CONTROL_FRAMES {
            self.control.pop_front();
        }
        self.control.push_back(msg);
    }

    pub(super) fn push_text(&mut self, msg: Message) {
        if self.text.len() >= STREAM_WS_MAX_TEXT_FRAMES {
            self.text.pop_front();
        }
        self.text.push_back(msg);
    }

    pub(super) fn push_video(&mut self, bytes: axum::body::Bytes) -> bool {
        let is_ghev = is_ghev_frame_bytes(&bytes);
        let is_key = is_ghev_keyframe_bytes(&bytes);
        let is_param_only = is_ghev_param_sets_only_bytes(&bytes);
        let is_discontinuity = is_ghev_discontinuity_bytes(&bytes);
        if (self.awaiting_keyframe || is_discontinuity) && is_ghev && !is_key && !is_param_only {
            self.awaiting_keyframe = true;
            self.awaiting_keyframe_since
                .get_or_insert_with(tokio::time::Instant::now);
            return false;
        }
        if !is_ghev {
            self.awaiting_keyframe = false;
            self.awaiting_keyframe_since = None;
        }
        if is_key {
            self.awaiting_keyframe = false;
            self.awaiting_keyframe_since = None;
            // Preserve HAS_PARAM_SETS-only frames (e.g. hvcC config) and drop stale deltas/older keyframes.
            self.video.retain(|m| match m {
                Message::Binary(prev) => is_ghev_param_sets_only_bytes(prev),
                _ => true,
            });
            if self.video.len() >= STREAM_WS_MAX_QUEUED_FRAMES {
                self.video.pop_front();
            }
            self.video.push_back(Message::Binary(bytes));
            return true;
        }
        if self.video.len() >= STREAM_WS_MAX_QUEUED_FRAMES {
            if is_ghev && !is_param_only {
                if !self.awaiting_keyframe {
                    self.awaiting_keyframe = true;
                    self.awaiting_keyframe_since = Some(tokio::time::Instant::now());
                }
                self.video.retain(|m| match m {
                    Message::Binary(prev) => {
                        is_ghev_keyframe_bytes(prev) || is_ghev_param_sets_only_bytes(prev)
                    }
                    _ => true,
                });
                return false;
            }
            // Non-GHEV binary (e.g. MJPEG) or param-only overflow: evict oldest entry to keep queue bounded.
            self.video.pop_front();
        }
        self.video.push_back(Message::Binary(bytes));
        true
    }

    pub(super) fn awaiting_keyframe_deadline(
        &self,
        timeout: Duration,
    ) -> Option<tokio::time::Instant> {
        self.awaiting_keyframe_since.map(|since| since + timeout)
    }

    pub(super) fn reset_keyframe_wait(&mut self) {
        self.awaiting_keyframe = true;
        self.awaiting_keyframe_since = Some(tokio::time::Instant::now());
    }

    pub(super) fn request_close(&mut self) {
        self.close_after_drain = true;
    }

    pub(super) fn abort(&mut self) {
        self.aborted = true;
    }

    pub(super) fn pop_next(&mut self) -> OutboundAction {
        if self.aborted {
            return OutboundAction::Abort;
        }
        if let Some(msg) = self.control.pop_front() {
            return OutboundAction::Send(msg);
        }
        if let Some(msg) = self.text.pop_front() {
            return OutboundAction::Send(msg);
        }
        if let Some(msg) = self.video.pop_front() {
            return OutboundAction::Send(msg);
        }
        if self.close_after_drain {
            return OutboundAction::Close;
        }
        OutboundAction::Wait
    }
}

pub(super) fn build_upstream_request(
    endpoint: &SidecarWsEndpoint,
) -> Option<tokio_tungstenite::tungstenite::http::Request<()>> {
    let mut req = endpoint.url.as_str().into_client_request().ok()?;
    let auth = format!("Bearer {}", endpoint.bearer_token).parse().ok()?;
    req.headers_mut().insert(AUTHORIZATION, auth);
    if let Some(host) = endpoint.wifi_host.as_deref()
        && let Ok(val) = host.parse()
    {
        req.headers_mut().insert("x-goat-wifi-host", val);
        if let Some(port) = endpoint.tailnet_port {
            req.headers_mut().insert("x-goat-tailnet-port", port.into());
        }
    }
    Some(req)
}
