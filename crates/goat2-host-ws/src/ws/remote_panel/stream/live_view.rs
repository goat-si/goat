//! Remote preview subscriptions and live-view control routing over `/mesh/panel_stream`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, HostFrame,
    LiveViewControlState, LiveViewController, MachineRef, PreviewFrameSurface,
};
use tokio::sync::{Notify, mpsc};

use super::guards::{PreviewControlKey, PreviewControlKeyRef, PreviewSubGuard};
use super::panel_stream::{StreamCommands, extract_live_view_req_id, forward_panel_stream};
use super::{REMOTE_LIVE_VIEW_CMD_QUEUE_CAP, RemotePanelConn, machine_label};
use crate::ws::{Sub, Tx, WsHost, send};

#[derive(Clone)]
pub(super) struct PreviewCommandTx {
    pub(super) queue: mpsc::Sender<ClientFrame>,
    /// 1-slot priority channel so explicit `LiveViewReleaseControl` ("Give back") is never
    /// dropped or silently lied about when the 64-slot input queue is saturated.
    pub(super) priority_release: Arc<Mutex<Option<ClientFrame>>>,
    pub(super) priority_notify: Arc<Notify>,
}

pub(super) enum RouteFailure {
    Absent,
    Overloaded,
    Closed,
}

fn live_view_route_target(frame: &ClientFrame) -> Option<(&str, PreviewFrameSurface)> {
    match frame {
        ClientFrame::LiveViewTakeControl {
            thread_id, surface, ..
        }
        | ClientFrame::LiveViewReleaseControl {
            thread_id, surface, ..
        }
        | ClientFrame::LiveViewInput {
            thread_id, surface, ..
        } => Some((thread_id.as_str(), *surface)),
        ClientFrame::LiveViewNavigate { thread_id, .. } => {
            Some((thread_id.as_str(), PreviewFrameSurface::Browser))
        }
        _ => None,
    }
}

fn take_live_view_req_id(frame: ClientFrame) -> String {
    match frame {
        ClientFrame::LiveViewTakeControl { req_id, .. }
        | ClientFrame::LiveViewReleaseControl { req_id, .. }
        | ClientFrame::LiveViewInput { req_id, .. }
        | ClientFrame::LiveViewNavigate { req_id, .. } => req_id,
        _ => String::new(),
    }
}

pub(super) fn try_route_live_view_control(
    conn: &RemotePanelConn,
    tx: &Tx,
    node_id: &str,
    peer_frame: ClientFrame,
) -> Result<(), Box<(RouteFailure, ClientFrame)>> {
    let Some((thread_id, surface)) = live_view_route_target(&peer_frame) else {
        return Err(Box::new((RouteFailure::Absent, peer_frame)));
    };
    // Capability gating (`MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL`) runs in `forward_panel_stream`
    // after `open_capable` finishes so pipelined take-control requests during handshake never race.
    let priority_handles = {
        let guard = conn
            .preview_controls
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some((_, _, sender)) = guard
            .get(&(node_id, thread_id, surface) as &dyn PreviewControlKeyRef)
            .and_then(|entries| entries.last())
        else {
            return Err(Box::new((RouteFailure::Absent, peer_frame)));
        };
        match sender.queue.try_send(peer_frame) {
            Ok(()) => return Ok(()),
            Err(mpsc::error::TrySendError::Full(frame)) => {
                if matches!(frame, ClientFrame::LiveViewReleaseControl { .. }) {
                    (
                        frame,
                        sender.queue.clone(),
                        Arc::clone(&sender.priority_release),
                        Arc::clone(&sender.priority_notify),
                    )
                } else {
                    return Err(Box::new((RouteFailure::Overloaded, frame)));
                }
            }
            Err(mpsc::error::TrySendError::Closed(frame)) => {
                return Err(Box::new((RouteFailure::Closed, frame)));
            }
        }
    };
    let (frame, queue, priority_release, priority_notify) = priority_handles;
    let prev = {
        let mut slot = priority_release.lock().unwrap_or_else(|p| p.into_inner());
        if queue.is_closed() {
            return Err(Box::new((RouteFailure::Closed, frame)));
        }
        slot.replace(frame)
    };
    priority_notify.notify_one();
    if let Some(prev) = prev
        && let Some(prev_req_id) = extract_live_view_req_id(&prev)
    {
        send(
            tx,
            HostFrame::command_err(
                prev_req_id.to_owned(),
                CommandError {
                    code: AgentSurfaceErrorCode::Unavailable,
                    reason: "overloaded".into(),
                    message: "Live-view input queue is full; slow down.".into(),
                    retryable: false,
                    details: None,
                },
            ),
        );
    }
    Ok(())
}

pub(super) fn route_live_view_or_error(
    conn: &RemotePanelConn,
    tx: &Tx,
    machine: &MachineRef,
    peer_frame: ClientFrame,
) -> bool {
    match try_route_live_view_control(conn, tx, &machine.node_id, peer_frame) {
        Ok(()) => true,
        Err(rejected) => {
            let (failure, frame) = *rejected;
            let req_id = take_live_view_req_id(frame);
            let (reason, message) = match failure {
                RouteFailure::Absent => (
                    "not_available",
                    "Open remote live view before taking control.".to_owned(),
                ),
                RouteFailure::Overloaded => (
                    "overloaded",
                    "Live-view input queue is full; slow down.".to_owned(),
                ),
                RouteFailure::Closed => (
                    "remote_unreachable",
                    format!("{} live view stream closed", machine_label(machine)),
                ),
            };
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    CommandError {
                        code: AgentSurfaceErrorCode::Unavailable,
                        reason: reason.into(),
                        message,
                        retryable: false,
                        details: None,
                    },
                ),
            );
            false
        }
    }
}

pub(super) fn route_live_view_release(
    conn: &RemotePanelConn,
    tx: &Tx,
    machine: &MachineRef,
    peer_frame: ClientFrame,
) {
    if let Err(rejected) = try_route_live_view_control(conn, tx, &machine.node_id, peer_frame)
        && let (
            _,
            ClientFrame::LiveViewReleaseControl {
                req_id,
                thread_id,
                surface,
                tab_id,
                ..
            },
        ) = *rejected
    {
        send(
            tx,
            HostFrame::command_ok(
                req_id,
                CommandValue {
                    live_view_control: Some(Box::new(LiveViewControlState {
                        thread_id,
                        surface,
                        tab_id,
                        controller: LiveViewController::None,
                        can_operate: true,
                        generation: 0,
                        viewport_width: None,
                        viewport_height: None,
                    })),
                    ..CommandValue::default()
                },
            ),
        );
    }
}

pub(super) fn subscribe_preview_frames(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemotePanelConn,
    subs: &mut HashMap<String, Sub>,
    machine: MachineRef,
    mut peer_frame: ClientFrame,
) {
    let ClientFrame::SubscribePreviewFrames {
        ref sub_id,
        ref thread_id,
        surface,
        machine: ref mut frame_machine,
        ..
    } = peer_frame
    else {
        return;
    };
    *frame_machine = None;
    let sub_id_owned = sub_id.clone();
    let sub_id_key: Arc<str> = Arc::from(sub_id.as_str());
    let effective_surface = surface.unwrap_or(PreviewFrameSurface::Desktop);
    let key = PreviewControlKey::new(&machine.node_id, thread_id.as_str(), effective_surface);

    conn.unsubscribe(&sub_id_owned);
    subs.remove(&sub_id_owned);
    let stream_kind = match effective_surface {
        PreviewFrameSurface::Browser => super::StreamKind::BrowserPreview,
        PreviewFrameSurface::Desktop => super::StreamKind::Preview,
    };
    let (cmd_tx, cmd_rx) = mpsc::channel(REMOTE_LIVE_VIEW_CMD_QUEUE_CAP);
    let priority_release = Arc::new(Mutex::new(None));
    let priority_notify = Arc::new(Notify::new());
    let generation = conn.alloc_generation();
    conn.preview_sub_keys
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(Arc::clone(&sub_id_key), (generation, key.clone()));
    conn.preview_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(key.clone())
        .or_default()
        .push((
            Arc::clone(&sub_id_key),
            generation,
            PreviewCommandTx {
                queue: cmd_tx,
                priority_release: Arc::clone(&priority_release),
                priority_notify: Arc::clone(&priority_notify),
            },
        ));
    let cleanup_guard = PreviewSubGuard {
        sub_id: sub_id_key,
        generation,
        key,
        controls: Arc::clone(&conn.preview_controls),
        sub_keys: Arc::clone(&conn.preview_sub_keys),
    };
    let sub_tx = tx.for_subscription();
    let live = sub_tx.live.clone();
    let host = Arc::clone(host);
    let handle = goat2_host_mesh::caller_authority::spawn(async move {
        let _guard = cleanup_guard;
        forward_panel_stream(
            host,
            sub_tx,
            machine,
            peer_frame,
            Some(StreamCommands::Preview {
                queue: cmd_rx,
                priority_release,
                priority_notify,
            }),
            stream_kind,
        )
        .await;
    });
    subs.insert(sub_id_owned, Sub::new(handle, None, live));
}
