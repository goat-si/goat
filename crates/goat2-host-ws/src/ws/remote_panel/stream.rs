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

mod fallback;
mod guards;
mod live_view;
mod panel_stream;
mod terminal;
#[cfg(test)]
mod tests;
mod unary;

#[cfg(test)]
use self::guards::TerminalKey;
use self::guards::{
    PreviewControlMap, PreviewSubKeysMap, TerminalInputMap, TerminalSubKeysMap, WorkspaceSubGuard,
    WorkspaceUpdateMap,
};
#[cfg(test)]
use self::live_view::try_route_live_view_control;
use self::live_view::{
    PreviewCommandTx, route_live_view_or_error, route_live_view_release, subscribe_preview_frames,
};
#[cfg(test)]
use self::panel_stream::extract_live_view_req_id;
#[cfg(test)]
pub(super) use self::panel_stream::is_terminal_stream_error;
pub(super) use self::panel_stream::{
    OpenPanelError, StreamKind, open_panel_stream_detailed, write_message, write_text,
};
use self::panel_stream::{StreamCommands, forward_panel_stream};
use self::terminal::{
    SubscribeTerminalArgs, TerminalCommandTx, handle_terminal_input, handle_terminal_resize,
    subscribe_terminal,
};
pub(super) use self::unary::forward_unary;

/// Bounded FIFO queue capacity for remote terminal input/resize frames per active stream.
pub(super) const REMOTE_TERMINAL_CMD_QUEUE_CAP: usize = 256;
/// Bounded FIFO queue capacity for remote live-view control/input frames per active stream
/// (matches `LIVE_VIEW_CONTROL_QUEUE_CAP` in `ws/mod.rs`).
pub(super) const REMOTE_LIVE_VIEW_CMD_QUEUE_CAP: usize = 64;

/// Per-UI-connection remote panel subscription registry (terminal streams, workspace watches, PR leases, live-view control).
#[derive(Default)]
pub(crate) struct RemotePanelConn {
    next_generation: u64,
    terminal_inputs: TerminalInputMap,
    terminal_sub_keys: TerminalSubKeysMap,
    terminal_fallback: fallback::FallbackTerminalMap,
    preview_controls: PreviewControlMap,
    preview_sub_keys: PreviewSubKeysMap,
    workspace_updates: WorkspaceUpdateMap,
}

impl Drop for RemotePanelConn {
    fn drop(&mut self) {
        fallback::abort_all(&self.terminal_fallback);
    }
}

impl RemotePanelConn {
    pub(super) fn alloc_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }

    pub(crate) fn unsubscribe(&mut self, sub_id: &str) {
        self.workspace_updates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
        let term_key = self
            .terminal_sub_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
        if let Some((gen_id, key)) = term_key {
            let mut guard = self
                .terminal_inputs
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if guard
                .get(&key)
                .is_some_and(|(id, g, _)| id.as_ref() == sub_id && *g == gen_id)
            {
                guard.remove(&key);
            }
        }
        let preview_key = self
            .preview_sub_keys
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
        if let Some((gen_id, key)) = preview_key {
            let mut guard = self
                .preview_controls
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(entries) = guard.get_mut(&key) {
                entries.retain(|(id, g, _)| !(id.as_ref() == sub_id && *g == gen_id));
                if entries.is_empty() {
                    guard.remove(&key);
                }
            }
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

fn spawn_simple_panel_stream(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemotePanelConn,
    subs: &mut HashMap<String, Sub>,
    machine: MachineRef,
    (sub_id, peer_frame, kind): (String, ClientFrame, StreamKind),
) {
    conn.unsubscribe(&sub_id);
    subs.remove(&sub_id);
    let sub_tx = tx.for_subscription();
    let live = sub_tx.live.clone();
    let host = Arc::clone(host);
    let handle = goat2_host_mesh::caller_authority::spawn(async move {
        forward_panel_stream(host, sub_tx, machine, peer_frame, None, kind).await;
    });
    subs.insert(sub_id, Sub::new(handle, None, live));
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
    let Some(machine_ref) = panel_machine(&frame) else {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    };
    if !crate::ws::remote_thread::is_remote(&**host, Some(machine_ref)) {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    }
    // Remote worktree base picker (`list_refs` without `threadId`) falls through to `vcs_refs`.
    // Machine-scoped settings frames without `threadId` fall through to `remote_settings`.
    if matches!(
        frame,
        ClientFrame::ListRefs {
            thread_id: None,
            ..
        } | ClientFrame::RescanGlobalSkills {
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
            machine: Some(machine),
        } => {
            handle_terminal_input(host, tx, conn, machine, terminal_id, data, thread_id);
            None
        }
        ClientFrame::TerminalResize {
            terminal_id,
            cols,
            rows,
            thread_id,
            machine: Some(machine),
        } => {
            handle_terminal_resize(
                host,
                tx,
                conn,
                machine,
                terminal_id,
                (cols, rows),
                thread_id,
            );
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
            machine: Some(machine),
        } => {
            subscribe_terminal(
                host,
                tx,
                conn,
                subs,
                machine,
                SubscribeTerminalArgs {
                    sub_id,
                    terminal_id,
                    after,
                    cols,
                    rows,
                    thread_id,
                    resize_notifications,
                },
            );
            None
        }
        ClientFrame::SubscribeWorkspace {
            sub_id,
            cwd,
            directories,
            thread_id,
            machine: Some(machine),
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
            let peer_frame = {
                let guard = conn
                    .workspace_updates
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if let Some((node_id, sender)) = guard.get(sub_id.as_str())
                    && node_id.as_ref() == machine.node_id.as_str()
                {
                    match sender.send(Some(peer_frame)) {
                        Ok(()) => return None,
                        Err(watch::error::SendError(Some(returned))) => returned,
                        Err(watch::error::SendError(None)) => unreachable!(),
                    }
                } else {
                    peer_frame
                }
            };
            conn.unsubscribe(&sub_id);
            subs.remove(&sub_id);
            let (cmd_tx, cmd_rx) = watch::channel(None);
            let sub_id_key: Arc<str> = Arc::from(sub_id.as_str());
            let ws_guard = WorkspaceSubGuard {
                sub_id: Arc::clone(&sub_id_key),
                sender: cmd_tx.clone(),
                updates: Arc::clone(&conn.workspace_updates),
            };
            conn.workspace_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sub_id_key, (Arc::from(machine.node_id.as_str()), cmd_tx));
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = Arc::clone(host);
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                let _guard = ws_guard;
                forward_panel_stream(
                    host,
                    sub_tx,
                    machine,
                    peer_frame,
                    Some(StreamCommands::Workspace(cmd_rx)),
                    StreamKind::Workspace,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        mut frame @ ClientFrame::SubscribePreviewFrames {
            machine: Some(_), ..
        } => {
            let ClientFrame::SubscribePreviewFrames {
                ref mut machine, ..
            } = frame
            else {
                return None;
            };
            let machine = machine.take()?;
            subscribe_preview_frames(host, tx, conn, subs, machine, frame);
            None
        }
        ClientFrame::LiveViewTakeControl {
            req_id,
            client_request_id,
            thread_id,
            surface,
            tab_id,
            machine: Some(machine),
        } => {
            let peer_frame = ClientFrame::LiveViewTakeControl {
                req_id,
                client_request_id,
                thread_id,
                machine: None,
                surface,
                tab_id,
            };
            route_live_view_or_error(conn, tx, &machine, peer_frame);
            None
        }
        ClientFrame::LiveViewReleaseControl {
            req_id,
            client_request_id,
            thread_id,
            surface,
            tab_id,
            machine: Some(machine),
        } => {
            let peer_frame = ClientFrame::LiveViewReleaseControl {
                req_id,
                client_request_id,
                thread_id,
                machine: None,
                surface,
                tab_id,
            };
            route_live_view_release(conn, tx, &machine, peer_frame);
            None
        }
        ClientFrame::LiveViewInput {
            req_id,
            thread_id,
            surface,
            tab_id,
            event,
            machine: Some(machine),
        } => {
            let peer_frame = ClientFrame::LiveViewInput {
                req_id,
                thread_id,
                machine: None,
                surface,
                tab_id,
                event,
            };
            route_live_view_or_error(conn, tx, &machine, peer_frame);
            None
        }
        ClientFrame::LiveViewNavigate {
            req_id,
            client_request_id,
            thread_id,
            tab_id,
            url,
            open_new_tab,
            machine: Some(machine),
        } => {
            let peer_frame = ClientFrame::LiveViewNavigate {
                req_id,
                client_request_id,
                thread_id,
                machine: None,
                tab_id,
                url,
                open_new_tab,
            };
            route_live_view_or_error(conn, tx, &machine, peer_frame);
            None
        }
        ClientFrame::SubscribePullRequest {
            sub_id,
            cwd,
            pull_request,
            thread_id,
            machine: Some(machine),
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
            let peer_frame = ClientFrame::SubscribePullRequest {
                sub_id: sub_id.clone(),
                cwd,
                pull_request,
                thread_id: Some(thread_id),
                machine: None,
            };
            spawn_simple_panel_stream(
                host,
                tx,
                conn,
                subs,
                machine,
                (sub_id, peer_frame, StreamKind::PullRequest),
            );
            None
        }
        ClientFrame::SubscribeVcsStatus {
            sub_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            machine: Some(machine),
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
            let peer_frame = ClientFrame::SubscribeVcsStatus {
                sub_id: sub_id.clone(),
                cwd,
                thread_id: Some(thread_id),
                include_pr,
                include_branch_changes,
                machine: None,
            };
            spawn_simple_panel_stream(
                host,
                tx,
                conn,
                subs,
                machine,
                (sub_id, peer_frame, StreamKind::VcsStatus),
            );
            None
        }
        ClientFrame::SubscribeVcsBranch {
            sub_id,
            cwd,
            thread_id,
            machine: Some(machine),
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
            let peer_frame = ClientFrame::SubscribeVcsBranch {
                sub_id: sub_id.clone(),
                cwd,
                thread_id: Some(thread_id),
                machine: None,
            };
            spawn_simple_panel_stream(
                host,
                tx,
                conn,
                subs,
                machine,
                (sub_id, peer_frame, StreamKind::VcsBranch),
            );
            None
        }
        frame @ ClientFrame::WorkspaceAssetUrl { .. } => {
            let machine = panel_machine(&frame).cloned()?;
            let ClientFrame::WorkspaceAssetUrl { ref req_id, .. } = frame else {
                return None;
            };
            let (host, tx, req_id) = (Arc::clone(host), tx.clone(), req_id.clone());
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
            let machine = panel_machine(&frame).cloned()?;
            let (host, tx) = (Arc::clone(host), tx.clone());
            let boxed = Box::new(frame);
            goat2_host_mesh::caller_authority::spawn(async move {
                super::git_action_stream::forward_git_run_action_stream(host, tx, machine, boxed)
                    .await;
            });
            None
        }
        other => {
            let machine = panel_machine(&other).cloned()?;
            let (host, tx) = (Arc::clone(host), tx.clone());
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
