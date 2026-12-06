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
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{panel_machine, panel_thread_id};
use crate::api::{Reason, command_error};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, read_hello, ws_config};
use crate::ws::peer::{
    MESH_CAP_UI_REMOTE_BROWSER_PREVIEW, MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL,
    MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PREVIEW, MESH_CAP_UI_REMOTE_VCS_STATUS,
    PEER_PANEL_STREAM_PATH, PeerIo,
};
use crate::ws::peer_open::{OpenRefusal, open_capable};
use crate::ws::{Sub, Tx, WsHost, error, send};

type TerminalInputMap =
    Arc<Mutex<HashMap<(String, String), (String, mpsc::UnboundedSender<ClientFrame>)>>>;
type PreviewControlKey = (String, String, PreviewFrameSurface);
type PreviewControlEntry = (String, mpsc::UnboundedSender<ClientFrame>);
type PreviewControlMap = Arc<Mutex<HashMap<PreviewControlKey, Vec<PreviewControlEntry>>>>;

/// Per-UI-connection remote panel subscription registry (terminal streams, workspace watches, PR leases, live-view control).
#[derive(Default)]
pub(crate) struct RemotePanelConn {
    terminal_inputs: TerminalInputMap,
    terminal_sub_keys: HashMap<String, (String, String)>,
    preview_controls: PreviewControlMap,
    preview_sub_keys: HashMap<String, PreviewControlKey>,
    workspace_updates: HashMap<String, (String, mpsc::UnboundedSender<ClientFrame>)>,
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
    if sender.send(peer_frame).is_err() {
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
        return false;
    }
    true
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
            let sent = conn
                .terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key)
                .is_some_and(|(_, sender)| sender.send(peer_frame.clone()).is_ok());
            if !sent {
                // Standalone input before `subscribe_terminal` (or when no stream is open) falls
                // back to `/mesh/rpc`, matching GOAT 1 `state/terminal.ts:103-112` and local host.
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
            let sent = conn
                .terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key)
                .is_some_and(|(_, sender)| sender.send(peer_frame.clone()).is_ok());
            if !sent {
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
            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
            let key = (machine.node_id.clone(), terminal_id.clone());
            conn.terminal_sub_keys.insert(sub_id.clone(), key.clone());
            conn.terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(key.clone(), (sub_id.clone(), cmd_tx));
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
                    Some(cmd_rx),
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
                && sender.send(peer_frame.clone()).is_ok()
            {
                return None;
            }
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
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
                    Some(cmd_rx),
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
            };
            let (commands_rx, cleanup_key) = if matches!(
                stream_kind,
                StreamKind::Preview | StreamKind::BrowserPreview
            ) {
                let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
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
                    .push((sub_id.clone(), cmd_tx));
                (Some(cmd_rx), Some(key))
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

pub(super) async fn forward_unary(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: Box<ClientFrame>,
) {
    let is_vcs_commits = matches!(*frame, ClientFrame::VcsCommits { .. });
    let is_vcs_diff = matches!(*frame, ClientFrame::VcsDiff { .. });
    let is_commit_diff =
        matches!(&*frame, ClientFrame::VcsDiff { scope, .. } if scope.as_str() == "commit");
    let is_vcs_patch = matches!(*frame, ClientFrame::VcsPatch { .. });
    let is_vcs_file_contents = matches!(*frame, ClientFrame::VcsDiffFileContents { .. });
    let req_id = match &*frame {
        ClientFrame::VcsCommits { req_id, .. }
        | ClientFrame::VcsDiff { req_id, .. }
        | ClientFrame::VcsPatch { req_id, .. }
        | ClientFrame::VcsDiffFileContents { req_id, .. } => req_id.clone(),
        _ => match serde_json::to_value(&*frame)
            .ok()
            .and_then(|v| v.get("reqId").and_then(Value::as_str).map(str::to_owned))
        {
            Some(id) => id,
            None => {
                error(&tx, None, None, "bad_frame", "missing reqId");
                return;
            }
        },
    };
    let thread_id = match panel_thread_id(&frame) {
        Some(id) => id.clone(),
        None => {
            let err = command_error(
                Reason::InvalidRequest,
                "remote panel request requires threadId",
            );
            if is_vcs_commits || is_vcs_diff || is_vcs_patch || is_vcs_file_contents {
                error(&tx, None, Some(req_id), &err.reason, &err.message);
            } else {
                send(&tx, HostFrame::command_err(req_id, err));
            }
            return;
        }
    };

    if let ClientFrame::VcsDiff {
        scope, commit_sha, ..
    } = &*frame
        && let Err((code, message)) =
            crate::checkpoint::validate_commit_selector(scope, commit_sha.as_deref())
    {
        error(&tx, None, Some(req_id), code, message);
        return;
    }
    match Box::pin(host.remote_panel_rpc(&machine, *frame)).await {
        Ok((value, actual_machine)) => {
            if is_vcs_commits {
                match serde_json::from_value(value) {
                    Ok(list) => send(
                        &tx,
                        HostFrame::VcsCommits {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            list,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid commits response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_diff {
                match serde_json::from_value::<goat2_contracts::DiffList>(value) {
                    Ok(diff)
                        if is_commit_diff
                            && diff.message.as_deref()
                                == Some("The commit scope is not available yet.") =>
                    {
                        error(
                            &tx,
                            None,
                            Some(req_id),
                            "unsupported",
                            "The remote host does not support commit diffs; update it to use this feature.",
                        )
                    }
                    Ok(diff) => send(
                        &tx,
                        HostFrame::VcsDiff {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            diff,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid diff response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_patch {
                match serde_json::from_value(value) {
                    Ok(patch) => send(
                        &tx,
                        HostFrame::VcsPatch {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            patch,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid patch response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_file_contents {
                match serde_json::from_value(value) {
                    Ok(contents) => send(
                        &tx,
                        HostFrame::VcsDiffFileContents {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            contents,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid diff file contents response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else {
                match serde_json::from_value::<CommandValue>(value) {
                    Ok(cmd_val) => send(&tx, HostFrame::command_ok(req_id, cmd_val)),
                    Err(_) => send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            command_error(
                                Reason::Internal,
                                format!(
                                    "{} returned an invalid panel response",
                                    machine_label(&machine)
                                ),
                            ),
                        ),
                    ),
                }
            }
        }
        Err(err) => {
            if is_vcs_commits || is_vcs_diff || is_vcs_patch || is_vcs_file_contents {
                error(&tx, None, Some(req_id), &err.reason, &err.message);
            } else {
                send(&tx, HostFrame::command_err(req_id, err));
            }
        }
    }
}

/// How long a remote preview may go without a sign of life from its machine (frames or its 1 s
/// keepalive ping) before this host wipes the picture and ends the stream.
pub(super) const PREVIEW_SILENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
pub(super) enum StreamKind {
    Terminal,
    Workspace,
    PullRequest,
    VcsStatus,
    VcsBranch,
    /// Live desktop preview frames (ui_remote_panels.preview/1).
    Preview,
    /// Live browser preview frames (ui_remote_panels.browser_preview/1).
    BrowserPreview,
}

pub(super) enum OpenPanelError {
    Forbidden,
    Transport,
}

pub(super) async fn open_panel_stream_detailed(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<(WebSocketStream<PeerIo>, crate::remote_links::PeerHello), OpenPanelError> {
    let opened = dialer
        .open_rpc_stream(&machine.node_id)
        .await
        .map_err(|_| OpenPanelError::Transport)?;
    if opened.expect_device.as_deref() != Some(machine.node_id.as_str()) {
        return Err(OpenPanelError::Transport);
    }
    let (mut socket, _) = match tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        opened.stream,
        Some(ws_config()),
    )
    .await
    {
        Ok(pair) => pair,
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) if resp.status().as_u16() == 403 => {
            return Err(OpenPanelError::Forbidden);
        }
        Err(_) => return Err(OpenPanelError::Transport),
    };
    let hello = read_hello(
        &mut socket,
        &HelloCheck {
            expect_device: opened.expect_device,
        },
    )
    .await
    .map_err(|_| OpenPanelError::Transport)?;
    Ok((socket, hello))
}

pub(super) async fn write_message(socket: &mut WebSocketStream<PeerIo>, msg: Message) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), socket.send(msg)).await,
        Ok(Ok(()))
    )
}

/// A write that, when `bounded` (a live preview), gives up at `at`: the stream then counts as lost.
async fn within(
    bounded: bool,
    at: tokio::time::Instant,
    write: impl std::future::Future<Output = bool>,
) -> bool {
    if bounded {
        tokio::time::timeout_at(at, write).await.unwrap_or(false)
    } else {
        write.await
    }
}

pub(super) async fn write_text(socket: &mut WebSocketStream<PeerIo>, text: String) -> bool {
    // A phone's stream reads its authority again before every write to the other machine (GOAT 1 #3148, review r2
    // P2): a phone removed after the dial writes nothing more, and the stream ends.
    if !goat2_host_mesh::caller_authority::still_allowed() {
        return false;
    }
    write_message(socket, Message::Text(text.into())).await
}

pub(super) fn is_terminal_stream_error(kind: StreamKind, code: Option<&str>) -> bool {
    if code == Some("payload_too_large") {
        return false;
    }
    if matches!(kind, StreamKind::PullRequest) {
        // Local `serve_pull_request_subscription` keeps the lease open across transient poll
        // errors (`rate_limited`, `timeout`, `busy`, `not_available`, `internal`, etc.); only
        // stop forwarding on permanent setup/validation rejections.
        return matches!(code, Some("thread_not_found" | "not_allowed" | "bad_frame"));
    }
    if matches!(kind, StreamKind::VcsStatus | StreamKind::VcsBranch) {
        // Keep VCS subscriptions open across transient refresh errors; stop on permanent
        // setup/validation rejections, including a folder that has no repository to watch.
        return matches!(
            code,
            Some(
                "thread_not_found"
                    | "not_allowed"
                    | "bad_frame"
                    | "not_available"
                    | "invalid_request"
            )
        );
    }
    true
}

fn extract_live_view_req_id(frame: &ClientFrame) -> Option<&str> {
    match frame {
        ClientFrame::LiveViewTakeControl { req_id, .. }
        | ClientFrame::LiveViewReleaseControl { req_id, .. }
        | ClientFrame::LiveViewInput { req_id, .. } => Some(req_id.as_str()),
        _ => None,
    }
}

fn is_allowed_remote_live_view_value(
    value: Option<&CommandValue>,
    expected_thread: &ThreadId,
) -> bool {
    let Some(val) = value else {
        return true;
    };
    let mut stripped = val.clone();
    let control_ok = stripped
        .live_view_control
        .take()
        .is_none_or(|ctrl| ctrl.thread_id == *expected_thread);
    let _ = stripped.live_view_input.take();
    control_ok && stripped == CommandValue::default()
}

fn drain_failed_live_view_reqs(
    tx: &Tx,
    pending_reqs: &mut HashSet<String>,
    commands: &mut Option<mpsc::UnboundedReceiver<ClientFrame>>,
    subscribed_thread_id: Option<&ThreadId>,
    kind: StreamKind,
    code: &str,
    message: &str,
) {
    if !matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview) {
        return;
    }
    if let Some(rx) = commands.as_mut() {
        while let Ok(cmd) = rx.try_recv() {
            if let Some(req_id) = extract_live_view_req_id(&cmd) {
                pending_reqs.insert(req_id.to_owned());
            }
        }
    }
    let unbounded = tx.unbounded();
    for req_id in pending_reqs.drain() {
        send(
            &unbounded,
            HostFrame::command_err(
                req_id,
                CommandError {
                    code: AgentSurfaceErrorCode::Unavailable,
                    reason: code.to_owned(),
                    message: message.to_owned(),
                    retryable: false,
                    details: None,
                },
            ),
        );
    }
    if let Some(tid) = subscribed_thread_id {
        send(
            &unbounded,
            HostFrame::LiveViewControlChanged {
                control: LiveViewControlState {
                    thread_id: tid.clone(),
                    surface: match kind {
                        StreamKind::BrowserPreview => PreviewFrameSurface::Browser,
                        _ => PreviewFrameSurface::Desktop,
                    },
                    tab_id: None,
                    controller: LiveViewController::None,
                    can_operate: false,
                    generation: 0,
                    viewport_width: None,
                    viewport_height: None,
                },
            },
        );
    }
}

async fn forward_panel_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
    initial: ClientFrame,
    mut commands: Option<mpsc::UnboundedReceiver<ClientFrame>>,
    kind: StreamKind,
) {
    // A remote preview fails closed: on any loss of the stream this host first wipes the picture
    // (Private, its gate closed) before the error, and B must show life (its 1 s preview keepalive)
    // within PREVIEW_SILENCE or the stream counts as lost.
    let subscribed_thread_id = match &initial {
        ClientFrame::SubscribePreviewFrames { thread_id, .. } => Some(thread_id.clone()),
        _ => None,
    };
    let preview = match (&kind, &subscribed_thread_id) {
        (StreamKind::Preview | StreamKind::BrowserPreview, Some(thread_id)) => Some(
            super::super::PreviewRelay::new(sub_id.clone(), thread_id.clone()),
        ),
        _ => None,
    };
    let mut pending_control_reqs: HashSet<String> = HashSet::new();
    let silence = if preview.is_some() {
        PREVIEW_SILENCE
    } else {
        Duration::from_secs(75)
    };
    // A preview's every wait in the loop ends by its silence deadline (fail closed on expiry).
    let bounded = preview.is_some();
    let fail = |code: &str,
                message: String,
                pending_reqs: &mut HashSet<String>,
                cmds: &mut Option<mpsc::UnboundedReceiver<ClientFrame>>| {
        if let Some(relay) = preview.as_ref() {
            relay.fail_closed(&tx.unbounded());
        }
        drain_failed_live_view_reqs(
            &tx,
            pending_reqs,
            cmds,
            subscribed_thread_id.as_ref(),
            kind,
            code,
            &message,
        );
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message);
    };
    let offline = || format!("{} is offline or unreachable", machine_label(&machine));
    let Some(dialer) = host.peer_dialer() else {
        fail(
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    };
    // One dial: the panel stream's own hello says whether the owner serves remote panels (and,
    // for live preview or live VCS status/branch streaming, its specific cap).
    let capability = match kind {
        StreamKind::Preview => MESH_CAP_UI_REMOTE_PREVIEW,
        StreamKind::BrowserPreview => MESH_CAP_UI_REMOTE_BROWSER_PREVIEW,
        StreamKind::VcsStatus | StreamKind::VcsBranch => MESH_CAP_UI_REMOTE_VCS_STATUS,
        _ => MESH_CAP_UI_REMOTE_PANELS,
    };
    let setup = open_capable(&*dialer, &machine, PEER_PANEL_STREAM_PATH, capability);
    let (mut socket, panel_hello, peer_supports_live_control) =
        match tokio::time::timeout(Duration::from_secs(10), setup).await {
            Ok(Ok(opened))
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    || opened
                        .hello
                        .hello
                        .capabilities
                        .iter()
                        .any(|c| c == MESH_CAP_UI_REMOTE_PANELS) =>
            {
                let supports_ctrl = opened
                    .hello
                    .hello
                    .capabilities
                    .iter()
                    .any(|c| c == MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL);
                (opened.socket, opened.hello, supports_ctrl)
            }
            Ok(Ok(_)) | Ok(Err(OpenRefusal::Outdated)) => {
                let what = match kind {
                    StreamKind::BrowserPreview => "its live browser preview",
                    StreamKind::Preview => "its live preview",
                    _ => "remote Files, terminal and Git",
                };
                fail(
                    "remote_outdated",
                    format!(
                        "{} runs an older GOAT 2; update it to use {what}",
                        machine_label(&machine)
                    ),
                    &mut pending_control_reqs,
                    &mut commands,
                );
                return;
            }
            _ => {
                fail(
                    "remote_unreachable",
                    offline(),
                    &mut pending_control_reqs,
                    &mut commands,
                );
                return;
            }
        };
    let Ok(encoded) = serde_json::to_string(&initial) else {
        fail(
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    };
    if !write_text(&mut socket, encoded).await {
        fail(
            "remote_unreachable",
            offline(),
            &mut pending_control_reqs,
            &mut commands,
        );
        return;
    }
    let deadline = tokio::time::sleep(silence);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                break;
            }
            cmd = async {
                match &mut commands {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if commands.is_some() => {
                let Some(cmd) = cmd else {
                    commands = None;
                    continue;
                };
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && let Some(req_id) = extract_live_view_req_id(&cmd)
                {
                    if !peer_supports_live_control {
                        send(
                            &tx.unbounded(),
                            HostFrame::command_err(
                                req_id.to_owned(),
                                CommandError {
                                    code: AgentSurfaceErrorCode::Unavailable,
                                    reason: "remote_outdated".into(),
                                    message: format!(
                                        "{} runs an older GOAT 2; update it to control its live view",
                                        machine_label(&machine)
                                    ),
                                    retryable: false,
                                    details: None,
                                },
                            ),
                        );
                        continue;
                    }
                    pending_control_reqs.insert(req_id.to_owned());
                }
                let Ok(encoded) = serde_json::to_string(&cmd) else { continue };
                if !write_text(&mut socket, encoded).await {
                    fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
            }
            incoming = socket.next() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(payload))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                        if !within(bounded, deadline.deadline(), write_message(&mut socket, Message::Pong(payload))).await {
                            fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                            break;
                        }
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                        continue;
                    }
                    _ => {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                };
                let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                    fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                };
                let frame_type = value.get("type").and_then(Value::as_str).unwrap_or("");
                if frame_type == "ping" {
                    let at = value.get("at").and_then(Value::as_str).unwrap_or("");
                    deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                    let pong = write_text(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string());
                    if !within(bounded, deadline.deadline(), pong).await {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    continue;
                }
                let allowed = match kind {
                    StreamKind::Terminal => matches!(frame_type, "terminal_output" | "terminal_exited" | "error"),
                    StreamKind::Workspace => matches!(frame_type, "workspace_watching" | "workspace_changed" | "error"),
                    StreamKind::PullRequest => matches!(frame_type, "pull_request_changed" | "error"),
                    StreamKind::VcsStatus => matches!(frame_type, "vcs_status_changed" | "error"),
                    StreamKind::VcsBranch => matches!(frame_type, "vcs_branch_changed" | "error"),
                    StreamKind::Preview | StreamKind::BrowserPreview => matches!(
                        frame_type,
                        "preview_frame" | "command_result" | "live_view_control_changed" | "error"
                    ),
                };
                if !allowed {
                    fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
                let frame_sub = value.get("subId").and_then(Value::as_str);
                let unsubscribed_control_reply =
                    matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                        && matches!(frame_type, "command_result" | "live_view_control_changed");
                if frame_type != "error"
                    && !unsubscribed_control_reply
                    && frame_sub != Some(sub_id.as_str())
                {
                    fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                    break;
                }
                if frame_type == "error" && frame_sub.is_some() && frame_sub != Some(sub_id.as_str()) {
                    continue;
                }
                let terminal_error = frame_type == "error"
                    && frame_sub == Some(sub_id.as_str())
                    && is_terminal_stream_error(kind, value.get("code").and_then(Value::as_str));
                let is_vcs_frame = matches!(frame_type, "vcs_status_changed" | "vcs_branch_changed");
                let is_preview_frame = frame_type == "preview_frame";
                let is_command_result = frame_type == "command_result";
                let is_control_changed = frame_type == "live_view_control_changed";
                if is_vcs_frame
                    && let Some(obj) = value.as_object_mut()
                    && let Ok(machine_val) = serde_json::to_value(&panel_hello.machine)
                {
                    obj.insert("machine".to_owned(), machine_val);
                }
                deadline.as_mut().reset(tokio::time::Instant::now() + silence);
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && is_command_result
                {
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let HostFrame::CommandResult {
                        ref req_id,
                        ok,
                        ref value,
                        ..
                    } = frame
                    else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let Some(expected_tid) = subscribed_thread_id.as_ref() else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    if !pending_control_reqs.remove(req_id)
                        || (ok && !is_allowed_remote_live_view_value(value.as_ref(), expected_tid))
                    {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    send(&tx.unbounded(), frame);
                    tx.burst_done();
                    continue;
                }
                if matches!(kind, StreamKind::Preview | StreamKind::BrowserPreview)
                    && is_control_changed
                {
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    let HostFrame::LiveViewControlChanged { ref control } = frame else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    if subscribed_thread_id.as_ref() != Some(&control.thread_id) {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    }
                    send(&tx.unbounded(), frame);
                    tx.burst_done();
                    continue;
                }
                if let Some(relay) = preview.as_ref()
                    && is_preview_frame
                {
                    // Never queue pictures: the slot keeps the newest event only, and any refusal
                    // from the owner (Paused, Private, Stopped, ...) closes the gate first, so a
                    // queued or in-flight JPEG from before it is dropped or cancelled here too.
                    let Ok(frame) = serde_json::from_value::<HostFrame>(value) else {
                        fail("remote_unreachable", offline(), &mut pending_control_reqs, &mut commands);
                        break;
                    };
                    relay.put(&tx.unbounded(), frame);
                    continue;
                }
                // A preview never waits on this host's queue: its few non-picture frames (errors) are
                // small, and waiting here would stop the silence limit from being watched.
                if !bounded {
                    tx.wait_drained().await;
                }
                send(&tx.unbounded(), value);
                tx.burst_done();
                if terminal_error {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}
