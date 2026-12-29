//! Forward an artifact change feed over the authenticated peer panel stream.
use std::{sync::Arc, time::Duration};

use futures_util::StreamExt;
use goat2_contracts::{ClientFrame, HostFrame, MachineRef};
use tokio_tungstenite::tungstenite::Message;

use super::peer::{
    MESH_CAP_UI_THREAD_ARTIFACTS, PEER_PANEL_STREAM_PATH, PEER_RPC_WRITE_TIMEOUT,
    close_peer_socket_bounded, write_peer_frame_bounded, write_peer_pong_bounded,
    write_peer_text_bounded,
};
use super::peer_open::{OpenRefusal, open_capable};
use super::{Tx, WsHost, error, send};

pub(super) async fn forward(host: Arc<dyn WsHost>, tx: Tx, machine: MachineRef, sub_id: String) {
    let fail = |code: &str, message: &str| {
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message)
    };
    let still_authorized = || {
        if goat2_host_mesh::caller_authority::still_allowed() {
            true
        } else {
            fail(
                "not_authorized",
                "The phone session is no longer authorized",
            );
            false
        }
    };
    if !still_authorized() {
        return;
    }
    let Some(dialer) = host.peer_dialer() else {
        fail("not_available", "The remote machine is unavailable");
        return;
    };
    let opened = tokio::time::timeout(
        Duration::from_secs(10),
        open_capable(
            &*dialer,
            &machine,
            PEER_PANEL_STREAM_PATH,
            MESH_CAP_UI_THREAD_ARTIFACTS,
        ),
    )
    .await;
    let mut socket = match opened {
        Ok(Ok(opened)) => opened.socket,
        Ok(Err(OpenRefusal::Outdated)) => {
            fail(
                "remote_outdated",
                "Update the remote machine to use its artifacts",
            );
            return;
        }
        _ => {
            fail("not_available", "The remote machine is unavailable");
            return;
        }
    };
    let request = ClientFrame::SubscribeArtifacts {
        sub_id: sub_id.clone(),
        machine: None,
    };
    let Ok(encoded) = serde_json::to_string(&request) else {
        fail("internal", "Could not encode the artifact subscription");
        close_peer_socket_bounded(&mut socket).await;
        return;
    };
    if !still_authorized() {
        close_peer_socket_bounded(&mut socket).await;
        return;
    }
    if !write_peer_text_bounded(&mut socket, encoded).await {
        fail("not_available", "The remote machine is unavailable");
        close_peer_socket_bounded(&mut socket).await;
        return;
    }
    while let Ok(Some(Ok(message))) =
        tokio::time::timeout(Duration::from_secs(90), socket.next()).await
    {
        if !still_authorized() {
            close_peer_socket_bounded(&mut socket).await;
            return;
        }
        match message {
            Message::Text(text) => {
                let Ok(frame) = serde_json::from_str::<HostFrame>(&text) else {
                    fail(
                        "not_available",
                        "The remote artifact feed sent an invalid frame",
                    );
                    close_peer_socket_bounded(&mut socket).await;
                    return;
                };
                match frame {
                    HostFrame::ArtifactUpdated {
                        sub_id: id,
                        artifact,
                        deleted,
                    } if id == sub_id => {
                        send(
                            &tx,
                            HostFrame::ArtifactUpdated {
                                sub_id: sub_id.clone(),
                                artifact,
                                deleted,
                            },
                        );
                        if tx.behind() {
                            tx.wait_drained().await;
                            fail(
                                "artifacts_resync",
                                "Artifact changes were missed; list artifacts and subscribe again",
                            );
                            close_peer_socket_bounded(&mut socket).await;
                            return;
                        }
                    }
                    HostFrame::Error {
                        sub_id: Some(id),
                        code,
                        message,
                        ..
                    } if id == sub_id => {
                        tx.wait_drained().await;
                        fail(&code, &message);
                        close_peer_socket_bounded(&mut socket).await;
                        return;
                    }
                    HostFrame::Ping { at } => {
                        if !write_peer_pong_bounded(&mut socket, &at).await {
                            break;
                        }
                    }
                    _ => {
                        fail(
                            "not_available",
                            "The remote artifact feed sent an unexpected frame",
                        );
                        close_peer_socket_bounded(&mut socket).await;
                        return;
                    }
                }
            }
            Message::Ping(data) => {
                let ok = write_peer_frame_bounded(
                    &mut socket,
                    Message::Pong(data),
                    PEER_RPC_WRITE_TIMEOUT,
                )
                .await;
                if !ok {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    fail("not_available", "The remote artifact feed disconnected");
    close_peer_socket_bounded(&mut socket).await;
}
