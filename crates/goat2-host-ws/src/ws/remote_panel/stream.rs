//! Sending-host UI socket bridge for remote-thread Files, terminal and Git/Version Control frames.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, HostFrame,
    LiveViewControlState, LiveViewController, MachineRef, PreviewFrameSurface, ThreadId,
};
use serde_json::Value;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{panel_machine, panel_thread_id};
use crate::api::{Reason, command_error};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, read_hello, ws_config};
use crate::ws::peer::{
    MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE, MESH_CAP_UI_REMOTE_BROWSER_PREVIEW,
    MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL, MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PREVIEW,
    MESH_CAP_UI_REMOTE_VCS_STATUS, PEER_PANEL_STREAM_PATH, PeerIo,
};
use crate::ws::peer_open::{OpenRefusal, open_capable};
use crate::ws::{Sub, Tx, WsHost, error, send};

mod panel_stream;
#[cfg(test)]
mod tests;
mod unary;

#[cfg(test)]
pub(super) use self::panel_stream::is_terminal_stream_error;
pub(super) use self::panel_stream::{
    OpenPanelError, StreamKind, open_panel_stream_detailed, write_message, write_text,
};
use self::panel_stream::{StreamCommands, extract_live_view_req_id, forward_panel_stream};
pub(super) use self::unary::forward_unary;

/// Bounded FIFO queue capacity for remote terminal input/resize frames per active stream.
pub(super) const REMOTE_TERMINAL_CMD_QUEUE_CAP: usize = 256;
/// Bounded FIFO queue capacity for remote live-view control/input frames per active stream
/// (matches `LIVE_VIEW_CONTROL_QUEUE_CAP` in `ws/mod.rs`).
pub(super) const REMOTE_LIVE_VIEW_CMD_QUEUE_CAP: usize = 64;

#[derive(Clone)]
struct PreviewCommandTx {
    queue: mpsc::Sender<ClientFrame>,
    /// 1-slot priority channel so explicit `LiveViewReleaseControl` ("Give back") is never
    /// dropped or silently lied about when the 64-slot input queue is saturated.
    priority_release: Arc<Mutex<Option<ClientFrame>>>,
    priority_notify: Arc<Notify>,
}

struct TerminalCommandTx {
    queue: mpsc::Sender<ClientFrame>,
    /// Latched on queue overflow so trailing chunks/newlines of a large paste are dropped quietly
    /// until the client resubscribes (matching local `terminal::ws` & `PeerTerminalInputGate`).
    stopped: bool,
    /// Latest resize frame parked out-of-band so resizes are never dropped when input is full.
    pending_resize: Arc<Mutex<Option<ClientFrame>>>,
    resize_notify: Arc<Notify>,
}

type TerminalInputMap = Arc<Mutex<HashMap<(String, String), (String, TerminalCommandTx)>>>;
type PreviewControlKey = (String, String, PreviewFrameSurface);
type PreviewControlEntry = (String, PreviewCommandTx);
type PreviewControlMap = Arc<Mutex<HashMap<PreviewControlKey, Vec<PreviewControlEntry>>>>;

enum TerminalQueueSend {
    Sent,
    Suppressed,
    Overflowed,
    NoStream,
}

fn try_send_terminal_input(
    conn: &RemotePanelConn,
    key: &(String, String),
    peer_frame: ClientFrame,
) -> TerminalQueueSend {
    let mut guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, entry)) = guard.get_mut(key) else {
        return TerminalQueueSend::NoStream;
    };
    if entry.stopped {
        return TerminalQueueSend::Suppressed;
    }
    match entry.queue.try_send(peer_frame) {
        Ok(()) => TerminalQueueSend::Sent,
        Err(mpsc::error::TrySendError::Full(_)) => {
            entry.stopped = true;
            TerminalQueueSend::Overflowed
        }
        Err(mpsc::error::TrySendError::Closed(_)) => TerminalQueueSend::NoStream,
    }
}

fn park_terminal_resize(
    conn: &RemotePanelConn,
    key: &(String, String),
    peer_frame: ClientFrame,
) -> bool {
    let guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, entry)) = guard.get(key) else {
        return false;
    };
    if entry.queue.is_closed() {
        return false;
    }
    *entry
        .pending_resize
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(peer_frame);
    entry.resize_notify.notify_one();
    true
}

/// Per-UI-connection remote panel subscription registry (terminal streams, workspace watches, PR leases, live-view control).
#[derive(Default)]
pub(crate) struct RemotePanelConn {
    terminal_inputs: TerminalInputMap,
    terminal_sub_keys: HashMap<String, (String, String)>,
    preview_controls: PreviewControlMap,
    preview_sub_keys: HashMap<String, PreviewControlKey>,
    workspace_updates: HashMap<String, (String, watch::Sender<Option<ClientFrame>>)>,
}

impl RemotePanelConn {
    pub(crate) fn unsubscribe(&mut self, sub_id: &str) {
        self.workspace_updates.remove(sub_id);
        if let Some(key) = self.terminal_sub_keys.remove(sub_id) {
            let mut guard = self
                .terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if guard.get(&key).is_some_and(|(id, _)| id == sub_id) {
                guard.remove(&key);
            }
        }
        if let Some(key) = self.preview_sub_keys.remove(sub_id) {
            let mut guard = self
                .preview_controls
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(entries) = guard.get_mut(&key) {
                entries.retain(|(id, _)| id != sub_id);
                if entries.is_empty() {
                    guard.remove(&key);
                }
            }
        }
    }
}

fn route_remote_live_view_control(
    conn: &RemotePanelConn,
    tx: &Tx,
    machine: &MachineRef,
    req_id: String,
    key: PreviewControlKey,
    peer_frame: ClientFrame,
    silent_when_absent: bool,
) -> bool {
    let sender = {
        let guard = conn
            .preview_controls
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard
            .get(&key)
            .and_then(|entries| entries.last())
            .map(|(_, sender)| sender.clone())
    };
    let Some(sender) = sender else {
        if !silent_when_absent {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    CommandError {
                        code: AgentSurfaceErrorCode::Unavailable,
                        reason: "not_available".into(),
                        message: "Open remote live view before taking control.".into(),
                        retryable: false,
                        details: None,
                    },
                ),
            );
        }
        return false;
    };
    // Defer capability gating (`MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL`) to `forward_panel_stream`
    // right after `open_capable` finishes, so pipelined take-control requests during handshake
    // never race to a false `remote_outdated` refusal (P1-4).
    match sender.queue.try_send(peer_frame) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(frame)) => {
            if matches!(frame, ClientFrame::LiveViewReleaseControl { .. }) {
                let prev = {
                    let mut slot = sender
                        .priority_release
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if sender.queue.is_closed() {
                        return false;
                    }
                    slot.replace(frame)
                };
                sender.priority_notify.notify_one();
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
                return true;
            }
            if !silent_when_absent {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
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
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            if !silent_when_absent {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
                        CommandError {
                            code: AgentSurfaceErrorCode::Unavailable,
                            reason: "remote_unreachable".into(),
                            message: format!("{} live view stream closed", machine_label(machine)),
                            retryable: false,
                            details: None,
                        },
                    ),
                );
            }
            false
        }
    }
}

pub(super) fn machine_label(machine: &MachineRef) -> &str {
    let name = machine.name.trim();
    if name.is_empty() {
        &machine.node_id
    } else {
        name
    }
}

/// Intercepts remote-addressed Files, terminal, and Git/Version Control frames on the UI socket.
/// Returns `None` if handled, or `Some(frame)` for local processing.
pub(in crate::ws) fn handle_ui_frame(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemotePanelConn,
    subs: &mut HashMap<String, Sub>,
) -> Option<ClientFrame> {
    if let ClientFrame::Unsubscribe { ref sub_id } = frame {
        conn.unsubscribe(sub_id);
        return Some(frame);
    }
    let Some(machine) = panel_machine(&frame).cloned() else {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    };
    if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    }
    // N7 remote worktree base picker sends `list_refs` with `machine` and no `threadId` over
    // `ui_list_refs/1`; let it fall through to `ws/mod.rs` (`vcs_refs::reply_for_host`).
    if matches!(
        frame,
        ClientFrame::ListRefs {
            thread_id: None,
            ..
        }
    ) {
        return Some(frame);
    }
    // Settings > Skills & MCP asks another machine for its own global skills (no thread), and
    // Settings > Source Control for its own CLIs (no thread): those are settings frames
    // (`ui_remote_settings.skills_mcp/1`, `ui_remote_settings.source_control/1`,
    // `remote_settings::handle_ui_frame`).
    if matches!(
        frame,
        ClientFrame::RescanGlobalSkills {
            thread_id: None,
            ..
        } | ClientFrame::ForgeProviders {
            thread_id: None,
            ..
        } | ClientFrame::CodexHooks {
            request: goat2_contracts::CodexHooksRequest::List {
                thread_id: None,
                ..
            } | goat2_contracts::CodexHooksRequest::Update {
                thread_id: None,
                ..
            },
            ..
        }
    ) {
        return Some(frame);
    }

    // Streaming & high-rate remote frames go over `/mesh/panel_stream`.
    match frame {
        ClientFrame::TerminalInput {
            terminal_id,
            data,
            thread_id,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    None,
                    None,
                    "terminal_error",
                    format!("{terminal_id}: remote terminal input requires threadId"),
                );
                return None;
            };
            let peer_frame = ClientFrame::TerminalInput {
                terminal_id: terminal_id.clone(),
                data,
                thread_id: Some(thread_id),
                machine: None,
            };
            let key = (machine.node_id.clone(), terminal_id.clone());
            match try_send_terminal_input(conn, &key, peer_frame.clone()) {
                TerminalQueueSend::Sent | TerminalQueueSend::Suppressed => {}
                TerminalQueueSend::Overflowed => {
                    error(
                        tx,
                        None,
                        None,
                        "terminal_error",
                        format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
                    );
                }
                TerminalQueueSend::NoStream => {
                    // Standalone input before `subscribe_terminal` (or when no stream is open) falls
                    // back to `/mesh/rpc`, matching GOAT 1 `state/terminal.ts:103-112` and local host.
                    let (host, tx) = (host.clone(), tx.clone());
                    goat2_host_mesh::caller_authority::spawn(async move {
                        if let Err(err) =
                            Box::pin(host.remote_panel_rpc(&machine, peer_frame)).await
                        {
                            error(
                                &tx,
                                None,
                                None,
                                "terminal_error",
                                format!("{terminal_id}: {}", err.message),
                            );
                        }
                    });
                }
            }
            None
        }
        ClientFrame::TerminalResize {
            terminal_id,
            cols,
            rows,
            thread_id,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    None,
                    None,
                    "terminal_error",
                    format!("{terminal_id}: remote terminal resize requires threadId"),
                );
                return None;
            };
            let peer_frame = ClientFrame::TerminalResize {
                terminal_id: terminal_id.clone(),
                cols,
                rows,
                thread_id: Some(thread_id),
                machine: None,
            };
            let key = (machine.node_id.clone(), terminal_id.clone());
            if !park_terminal_resize(conn, &key, peer_frame.clone()) {
                let (host, tx) = (host.clone(), tx.clone());
                goat2_host_mesh::caller_authority::spawn(async move {
                    if let Err(err) = Box::pin(host.remote_panel_rpc(&machine, peer_frame)).await {
                        error(
                            &tx,
                            None,
                            None,
                            "terminal_error",
                            format!("{terminal_id}: {}", err.message),
                        );
                    }
                });
            }
            None
        }
        ClientFrame::SubscribeTerminal {
            sub_id,
            terminal_id,
            after,
            cols,
            rows,
            thread_id,
            resize_notifications,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "remote subscribe_terminal requires threadId",
                );
                return None;
            };
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let (cmd_tx, cmd_rx) = mpsc::channel(REMOTE_TERMINAL_CMD_QUEUE_CAP);
            let pending_resize = Arc::new(Mutex::new(None));
            let resize_notify = Arc::new(Notify::new());
            let key = (machine.node_id.clone(), terminal_id.clone());
            conn.terminal_sub_keys.insert(sub_id.clone(), key.clone());
            conn.terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    key.clone(),
                    (
                        sub_id.clone(),
                        TerminalCommandTx {
                            queue: cmd_tx,
                            stopped: false,
                            pending_resize: pending_resize.clone(),
                            resize_notify: resize_notify.clone(),
                        },
                    ),
                );
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let initial = ClientFrame::SubscribeTerminal {
                sub_id: sub_id.clone(),
                terminal_id,
                after,
                cols,
                rows,
                thread_id: Some(thread_id),
                machine: None,
                resize_notifications,
            };
            let cleanup_map = conn.terminal_inputs.clone();
            let cleanup_sub_id = sub_id.clone();
            let host = host.clone();
            let handle: JoinHandle<()> = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    cleanup_sub_id.clone(),
                    initial,
                    Some(StreamCommands::Terminal {
                        queue: cmd_rx,
                        pending_resize,
                        resize_notify,
                    }),
                    StreamKind::Terminal,
                )
                .await;
                let mut guard = cleanup_map.lock().unwrap_or_else(|p| p.into_inner());
                if guard.get(&key).is_some_and(|(id, _)| id == &cleanup_sub_id) {
                    guard.remove(&key);
                }
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::SubscribeWorkspace {
            sub_id,
            cwd,
            directories,
            thread_id,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "remote subscribe_workspace requires threadId",
                );
                return None;
            };
            let peer_frame = ClientFrame::SubscribeWorkspace {
                sub_id: sub_id.clone(),
                cwd,
                directories,
                thread_id: Some(thread_id),
                machine: None,
            };
            if let Some((node_id, sender)) = conn.workspace_updates.get(&sub_id)
                && node_id == &machine.node_id
                && sender.send(Some(peer_frame.clone())).is_ok()
            {
                return None;
            }
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let (cmd_tx, cmd_rx) = watch::channel(None);
            conn.workspace_updates
                .insert(sub_id.clone(), (machine.node_id.clone(), cmd_tx));
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    peer_frame,
                    Some(StreamCommands::Workspace(cmd_rx)),
                    StreamKind::Workspace,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        // H6: the thread's machine captures and gates; this host relays its frames latest-only.
        // For browser live view, keep a bidirectional command channel on the same `/mesh/panel_stream`
        // so takeover & input ride the active stream and closing/unsubscribing releases control on the peer.
        ClientFrame::SubscribePreviewFrames {
            sub_id,
            thread_id,
            surface,
            tab_id,
            bundle_id,
            target,
            max_width,
            frame_interval_ms,
            frame_cap,
            ..
        } => {
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let effective_surface = surface.unwrap_or(PreviewFrameSurface::Desktop);
            let stream_kind = match effective_surface {
                PreviewFrameSurface::Browser => StreamKind::BrowserPreview,
                PreviewFrameSurface::Desktop => StreamKind::Preview,
            };
            let peer_frame = ClientFrame::SubscribePreviewFrames {
                sub_id: sub_id.clone(),
                thread_id: thread_id.clone(),
                machine: None,
                surface,
                tab_id,
                bundle_id,
                target,
                max_width,
                frame_interval_ms,
                frame_cap,
            };
            let (commands_rx, cleanup_key) = if matches!(
                stream_kind,
                StreamKind::Preview | StreamKind::BrowserPreview
            ) {
                let (cmd_tx, cmd_rx) = mpsc::channel(REMOTE_LIVE_VIEW_CMD_QUEUE_CAP);
                let priority_release = Arc::new(Mutex::new(None));
                let priority_notify = Arc::new(Notify::new());
                let key = (
                    machine.node_id.clone(),
                    thread_id.as_str().to_owned(),
                    effective_surface,
                );
                conn.preview_sub_keys.insert(sub_id.clone(), key.clone());
                conn.preview_controls
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .entry(key.clone())
                    .or_default()
                    .push((
                        sub_id.clone(),
                        PreviewCommandTx {
                            queue: cmd_tx,
                            priority_release: priority_release.clone(),
                            priority_notify: priority_notify.clone(),
                        },
                    ));
                (
                    Some(StreamCommands::Preview {
                        queue: cmd_rx,
                        priority_release,
                        priority_notify,
                    }),
                    Some(key),
                )
            } else {
                (None, None)
            };
            let cleanup_map = conn.preview_controls.clone();
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    id.clone(),
                    peer_frame,
                    commands_rx,
                    stream_kind,
                )
                .await;
                if let Some(key) = cleanup_key {
                    let mut guard = cleanup_map.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(entries) = guard.get_mut(&key) {
                        entries.retain(|(sub, _)| sub != &id);
                        if entries.is_empty() {
                            guard.remove(&key);
                        }
                    }
                }
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::LiveViewTakeControl {
            req_id,
            client_request_id,
            thread_id,
            surface,
            tab_id,
            ..
        } => {
            let key = (
                machine.node_id.clone(),
                thread_id.as_str().to_owned(),
                surface,
            );
            let peer_frame = ClientFrame::LiveViewTakeControl {
                req_id: req_id.clone(),
                client_request_id,
                thread_id,
                machine: None,
                surface,
                tab_id,
            };
            route_remote_live_view_control(conn, tx, &machine, req_id, key, peer_frame, false);
            None
        }
        ClientFrame::LiveViewReleaseControl {
            req_id,
            client_request_id,
            thread_id,
            surface,
            tab_id,
            ..
        } => {
            let key = (
                machine.node_id.clone(),
                thread_id.as_str().to_owned(),
                surface,
            );
            let peer_frame = ClientFrame::LiveViewReleaseControl {
                req_id: req_id.clone(),
                client_request_id,
                thread_id: thread_id.clone(),
                machine: None,
                surface,
                tab_id: tab_id.clone(),
            };
            if !route_remote_live_view_control(
                conn,
                tx,
                &machine,
                req_id.clone(),
                key,
                peer_frame,
                true,
            ) {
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
            None
        }
        ClientFrame::LiveViewInput {
            req_id,
            thread_id,
            surface,
            tab_id,
            event,
            ..
        } => {
            let key = (
                machine.node_id.clone(),
                thread_id.as_str().to_owned(),
                surface,
            );
            let peer_frame = ClientFrame::LiveViewInput {
                req_id: req_id.clone(),
                thread_id,
                machine: None,
                surface,
                tab_id,
                event,
            };
            route_remote_live_view_control(conn, tx, &machine, req_id, key, peer_frame, false);
            None
        }
        ClientFrame::LiveViewNavigate {
            req_id,
            client_request_id,
            thread_id,
            tab_id,
            url,
            open_new_tab,
            ..
        } => {
            let key = (
                machine.node_id.clone(),
                thread_id.as_str().to_owned(),
                PreviewFrameSurface::Browser,
            );
            let peer_frame = ClientFrame::LiveViewNavigate {
                req_id: req_id.clone(),
                client_request_id,
                thread_id,
                machine: None,
                tab_id,
                url,
                open_new_tab,
            };
            route_remote_live_view_control(conn, tx, &machine, req_id, key, peer_frame, false);
            None
        }
        ClientFrame::SubscribePullRequest {
            sub_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "remote subscribe_pull_request requires threadId",
                );
                return None;
            };
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let peer_frame = ClientFrame::SubscribePullRequest {
                sub_id: sub_id.clone(),
                cwd,
                pull_request,
                thread_id: Some(thread_id),
                machine: None,
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    peer_frame,
                    None,
                    StreamKind::PullRequest,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::SubscribeVcsStatus {
            sub_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "remote subscribe_vcs_status requires threadId",
                );
                return None;
            };
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let peer_frame = ClientFrame::SubscribeVcsStatus {
                sub_id: sub_id.clone(),
                cwd,
                thread_id: Some(thread_id),
                include_pr,
                include_branch_changes,
                machine: None,
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    peer_frame,
                    None,
                    StreamKind::VcsStatus,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::SubscribeVcsBranch {
            sub_id,
            cwd,
            thread_id,
            ..
        } => {
            let Some(thread_id) = thread_id else {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "remote subscribe_vcs_branch requires threadId",
                );
                return None;
            };
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let peer_frame = ClientFrame::SubscribeVcsBranch {
                sub_id: sub_id.clone(),
                cwd,
                thread_id: Some(thread_id),
                machine: None,
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    peer_frame,
                    None,
                    StreamKind::VcsBranch,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::WorkspaceAssetUrl { ref req_id, .. } => {
            // H3: that machine mints the URL, this host serves its bytes over the peer link.
            let (host, tx, req_id) = (host.clone(), tx.clone(), req_id.clone());
            let frame = frame.clone();
            goat2_host_mesh::caller_authority::spawn(async move {
                let reply = Box::pin(host.remote_asset_url(&machine, frame)).await;
                send(
                    &tx,
                    match reply {
                        Ok(value) => HostFrame::command_ok(req_id, value),
                        Err(error) => HostFrame::command_err(req_id, error),
                    },
                );
            });
            None
        }
        frame @ ClientFrame::GitRunAction { .. } => {
            let (host, tx) = (host.clone(), tx.clone());
            let boxed = Box::new(frame);
            goat2_host_mesh::caller_authority::spawn(async move {
                super::git_action_stream::forward_git_run_action_stream(host, tx, machine, boxed)
                    .await;
            });
            None
        }
        other => {
            let (host, tx) = (host.clone(), tx.clone());
            let boxed = Box::new(other);
            goat2_host_mesh::caller_authority::spawn(async move {
                forward_unary(host, tx, machine, boxed).await;
            });
            None
        }
    }
}

fn clear_reused_local_sub(conn: &mut RemotePanelConn, frame: &ClientFrame) {
    match frame {
        ClientFrame::SubscribeTerminal { sub_id, .. }
        | ClientFrame::SubscribeWorkspace { sub_id, .. }
        | ClientFrame::SubscribePullRequest { sub_id, .. }
        | ClientFrame::SubscribeVcsStatus { sub_id, .. }
        | ClientFrame::SubscribeVcsBranch { sub_id, .. }
        | ClientFrame::SubscribePreviewFrames { sub_id, .. } => conn.unsubscribe(sub_id),
        _ => {}
    }
}
