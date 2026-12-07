//! Streaming remote `ClientFrame::GitRunAction` bridge over `/mesh/panel_stream`.
//!
//! Peers advertising `MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM` execute `git_run_action` on a
//! `/mesh/panel_stream` connection and push bounded `HostFrame::GitActionProgress` frames ahead
//! of `command_result`. Peers that only advertise `MESH_CAP_UI_REMOTE_PANELS` seamlessly fall
//! back to unary `/mesh/rpc`.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, GitActionProgressEvent, HostFrame, MachineRef,
};
use goat2_host_ports::ws::remote_panel::clear_panel_machine;
use goat2_host_ports::ws::remote_panel::{requires_fork_create, requires_pr_templates};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::panel_thread_id;
use super::stream::{
    OpenPanelError, forward_unary, machine_label, open_panel_stream_detailed, write_message,
    write_text,
};
use crate::api::{Reason, command_error};
use crate::ws::peer::{
    MESH_CAP_UI_REMOTE_CREATE_PR_FORK, MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM,
    MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PR_TEMPLATES, PEER_CARDS_PATH,
    PEER_PANEL_STREAM_PATH, PeerIo,
};
use crate::ws::{
    MAX_GIT_ACTION_LIFECYCLE_EVENTS, MAX_GIT_ACTION_OUTPUT_FRAMES, Tx, WsHost, send,
    try_send_bounded_git_progress_text,
};

fn remote_unreachable_error(machine: &MachineRef) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::Unavailable,
        reason: "remote_unreachable".into(),
        message: format!("{} is offline or unreachable", machine_label(machine)),
        retryable: true,
        details: None,
    }
}

fn remote_outdated_error(machine: &MachineRef) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: format!(
            "{} runs an older GOAT 2; update it to use remote Files, terminal and Git",
            machine_label(machine)
        ),
        retryable: false,
        details: None,
    }
}

pub(super) async fn forward_git_run_action_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: Box<ClientFrame>,
) {
    let req_id = match &*frame {
        ClientFrame::GitRunAction { req_id, .. } => req_id.clone(),
        _ => return,
    };
    if panel_thread_id(&frame).is_none() {
        send(
            &tx,
            HostFrame::command_err(
                req_id,
                command_error(
                    Reason::InvalidRequest,
                    "remote panel request requires threadId",
                ),
            ),
        );
        return;
    }
    let Some(dialer) = host.peer_dialer() else {
        send(
            &tx,
            HostFrame::command_err(req_id, remote_unreachable_error(&machine)),
        );
        return;
    };

    enum StreamSetup {
        Ready(Box<WebSocketStream<PeerIo>>, MachineRef),
        FallbackUnary,
        Outdated,
        Forbidden,
        Unreachable,
    }
    let setup = async {
        let (cards, hello) =
            match open_panel_stream_detailed(&*dialer, &machine, PEER_CARDS_PATH).await {
                Ok(pair) => pair,
                Err(OpenPanelError::Forbidden) => return StreamSetup::Forbidden,
                Err(OpenPanelError::Transport) => return StreamSetup::Unreachable,
            };
        drop(cards);
        if requires_fork_create(&frame)
            && !hello
                .hello
                .capabilities
                .iter()
                .any(|c| c == MESH_CAP_UI_REMOTE_CREATE_PR_FORK)
        {
            return StreamSetup::Outdated;
        }
        if requires_pr_templates(&frame)
            && !hello
                .hello
                .capabilities
                .iter()
                .any(|c| c == MESH_CAP_UI_REMOTE_PR_TEMPLATES)
        {
            return StreamSetup::Outdated;
        }
        if !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_REMOTE_PANELS)
        {
            return StreamSetup::Outdated;
        }
        if !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM)
        {
            return StreamSetup::FallbackUnary;
        }
        match open_panel_stream_detailed(&*dialer, &machine, PEER_PANEL_STREAM_PATH).await {
            Ok((socket, panel_hello))
                if panel_hello
                    .hello
                    .capabilities
                    .iter()
                    .any(|c| c == MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM)
                    && (!requires_pr_templates(&frame)
                        || panel_hello
                            .hello
                            .capabilities
                            .iter()
                            .any(|c| c == MESH_CAP_UI_REMOTE_PR_TEMPLATES))
                    && (!requires_fork_create(&frame)
                        || panel_hello
                            .hello
                            .capabilities
                            .iter()
                            .any(|c| c == MESH_CAP_UI_REMOTE_CREATE_PR_FORK)) =>
            {
                StreamSetup::Ready(Box::new(socket), panel_hello.machine)
            }
            Ok(_) => StreamSetup::FallbackUnary,
            Err(OpenPanelError::Forbidden) => StreamSetup::Forbidden,
            Err(OpenPanelError::Transport) => StreamSetup::Unreachable,
        }
    };
    let (socket, actual_machine) = match tokio::time::timeout(Duration::from_secs(10), setup).await
    {
        Ok(StreamSetup::Ready(socket, actual_machine)) => (*socket, actual_machine),
        Ok(StreamSetup::FallbackUnary) => {
            forward_unary(host, tx, machine, frame).await;
            return;
        }
        Ok(StreamSetup::Outdated) => {
            send(
                &tx,
                HostFrame::command_err(req_id, remote_outdated_error(&machine)),
            );
            return;
        }
        Ok(StreamSetup::Forbidden) => {
            send(
                &tx,
                HostFrame::command_err(
                    req_id,
                    command_error(
                        Reason::NotAllowed,
                        format!(
                            "{} does not allow Git writes from this host",
                            machine_label(&machine)
                        ),
                    ),
                ),
            );
            return;
        }
        Ok(StreamSetup::Unreachable) | Err(_) => {
            send(
                &tx,
                HostFrame::command_err(req_id, remote_unreachable_error(&machine)),
            );
            return;
        }
    };

    let mut peer_frame = *frame;
    clear_panel_machine(&mut peer_frame);
    let Ok(encoded) = serde_json::to_string(&peer_frame) else {
        send(
            &tx,
            HostFrame::command_err(
                req_id,
                command_error(Reason::Internal, "failed to encode git_run_action"),
            ),
        );
        return;
    };
    run_git_action_stream_exchange(socket, tx, machine, actual_machine, req_id, encoded).await;
}

async fn run_git_action_stream_exchange(
    mut socket: WebSocketStream<PeerIo>,
    tx: Tx,
    machine: MachineRef,
    actual_machine: MachineRef,
    req_id: String,
    encoded: String,
) {
    let unknown_outcome = || {
        HostFrame::command_err(
            req_id.clone(),
            command_error(
                Reason::UnknownOutcome,
                format!(
                    "Lost connection to {} while running Git action; check before trying again.",
                    machine_label(&machine)
                ),
            ),
        )
    };
    // Once we begin writing the mutating `git_run_action` frame, bytes may have reached the peer
    // before a write timeout or transport error, so every failure from this point on reports
    // non-retryable `unknown_outcome` rather than retryable `remote_unreachable`.
    if !write_text(&mut socket, encoded).await {
        send(&tx, unknown_outcome());
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
        return;
    }

    let mut lifecycle_count = 0usize;
    let mut output_count = 0usize;
    let deadline = tokio::time::sleep(Duration::from_secs(75));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                send(&tx, unknown_outcome());
                break;
            }
            incoming = socket.next() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(payload))) => {
                        if !write_message(&mut socket, Message::Pong(payload)).await {
                            send(&tx, unknown_outcome());
                            break;
                        }
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    _ => {
                        send(&tx, unknown_outcome());
                        break;
                    }
                };
                let Ok(host_frame) = serde_json::from_str::<HostFrame>(&text) else {
                    send(&tx, unknown_outcome());
                    break;
                };
                match host_frame {
                    HostFrame::Ping { at } => {
                        if !write_text(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await {
                            send(&tx, unknown_outcome());
                            break;
                        }
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                    }
                    HostFrame::GitActionProgress {
                        req_id: frame_req,
                        cwd,
                        action,
                        event,
                        ..
                    } if frame_req == req_id => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        let is_hook_output =
                            matches!(event, GitActionProgressEvent::HookOutput { .. });
                        let (count, max_count) = if is_hook_output {
                            (&mut output_count, MAX_GIT_ACTION_OUTPUT_FRAMES)
                        } else {
                            (&mut lifecycle_count, MAX_GIT_ACTION_LIFECYCLE_EVENTS)
                        };
                        if *count >= max_count {
                            continue;
                        }
                        let stamped = HostFrame::GitActionProgress {
                            req_id: frame_req,
                            cwd,
                            action,
                            event,
                            machine: Some(actual_machine.clone()),
                        };
                        if let Ok(serialized) = serde_json::to_string(&stamped)
                            && try_send_bounded_git_progress_text(&tx, serialized, is_hook_output)
                        {
                            *count += 1;
                        }
                    }
                    result @ HostFrame::CommandResult { .. } => {
                        let matches_req = matches!(
                            &result,
                            HostFrame::CommandResult { req_id: frame_req, .. } if frame_req == &req_id
                        );
                        if !matches_req {
                            send(&tx, unknown_outcome());
                            break;
                        }
                        send(&tx, result);
                        break;
                    }
                    _ => {
                        send(&tx, unknown_outcome());
                        break;
                    }
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::peer::peer_io;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn sample_machine() -> MachineRef {
        serde_json::from_value(serde_json::json!({
            "nodeId": "device-b",
            "name": "Mac B"
        }))
        .expect("machine ref")
    }

    #[tokio::test]
    async fn post_send_peer_drop_returns_unknown_outcome_not_remote_unreachable() {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let client_ws =
            WebSocketStream::from_raw_socket(peer_io(Vec::new(), client_io), Role::Client, None)
                .await;
        let mut server_ws =
            WebSocketStream::from_raw_socket(peer_io(Vec::new(), server_io), Role::Server, None)
                .await;

        let (received_tx, received_rx) = tokio::sync::oneshot::channel::<String>();
        let server_task = tokio::spawn(async move {
            if let Some(Ok(Message::Text(text))) = server_ws.next().await {
                let _ = received_tx.send(text.to_string());
            }
            // Drop without sending command_result (peer may have already mutated).
            drop(server_ws);
        });

        let (raw_tx, mut rx) = mpsc::unbounded_channel();
        let tx = Tx::new(raw_tx, 1 << 20);
        let machine = sample_machine();
        run_git_action_stream_exchange(
            client_ws,
            tx,
            machine.clone(),
            machine,
            "req-drop".to_owned(),
            r#"{"type":"git_run_action","reqId":"req-drop"}"#.to_owned(),
        )
        .await;
        server_task.await.expect("server task");
        let received = received_rx.await.expect("peer received command");
        assert!(received.contains("git_run_action"), "{received}");

        let out = rx.recv().await.expect("command_result frame");
        let parsed: serde_json::Value = serde_json::from_str(&out.into_text()).expect("json");
        assert_eq!(parsed["type"], "command_result");
        assert_eq!(parsed["reqId"], "req-drop");
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["error"]["reason"], "unknown_outcome");
        assert_eq!(parsed["error"]["retryable"], false);
    }

    #[tokio::test]
    async fn write_error_after_send_starts_returns_unknown_outcome_not_remote_unreachable() {
        let (client_io, server_io) = tokio::io::duplex(64);
        let client_ws =
            WebSocketStream::from_raw_socket(peer_io(Vec::new(), client_io), Role::Client, None)
                .await;
        // Close server half before client writes -> `write_text` fails with BrokenPipe.
        drop(server_io);

        let (raw_tx, mut rx) = mpsc::unbounded_channel();
        let tx = Tx::new(raw_tx, 1 << 20);
        let machine = sample_machine();
        run_git_action_stream_exchange(
            client_ws,
            tx,
            machine.clone(),
            machine,
            "req-write-err".to_owned(),
            r#"{"type":"git_run_action","reqId":"req-write-err"}"#.to_owned(),
        )
        .await;

        let out = rx.recv().await.expect("command_result frame");
        let parsed: serde_json::Value = serde_json::from_str(&out.into_text()).expect("json");
        assert_eq!(parsed["type"], "command_result");
        assert_eq!(parsed["reqId"], "req-write-err");
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["error"]["reason"], "unknown_outcome");
        assert_eq!(parsed["error"]["retryable"], false);
    }
}
