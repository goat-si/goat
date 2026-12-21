//! Forward an artifact change feed over the authenticated peer panel stream.
use std::{sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, MachineRef};
use tokio_tungstenite::tungstenite::Message;

use super::peer::{MESH_CAP_UI_THREAD_ARTIFACTS, PEER_PANEL_STREAM_PATH};
use super::peer_open::{OpenRefusal, open_capable};
use super::{Tx, WsHost, error, send};

pub(super) async fn forward(host: Arc<dyn WsHost>, tx: Tx, machine: MachineRef, sub_id: String) {
    let fail = |code: &str, message: &str| {
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message)
    };
    if !goat2_host_mesh::caller_authority::still_allowed() {
        fail(
            "not_authorized",
            "The phone session is no longer authorized",
        );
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
        return;
    };
    if !goat2_host_mesh::caller_authority::still_allowed() {
        fail(
            "not_authorized",
            "The phone session is no longer authorized",
        );
        return;
    }
    if !matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            socket.send(Message::Text(encoded.into()))
        )
        .await,
        Ok(Ok(()))
    ) {
        fail("not_available", "The remote machine is unavailable");
        return;
    }
    while let Ok(Some(Ok(message))) =
        tokio::time::timeout(Duration::from_secs(90), socket.next()).await
    {
        if !goat2_host_mesh::caller_authority::still_allowed() {
            fail(
                "not_authorized",
                "The phone session is no longer authorized",
            );
            return;
        }
        match message {
            Message::Text(text) => {
                let Ok(frame) = serde_json::from_str::<HostFrame>(&text) else {
                    fail(
                        "not_available",
                        "The remote artifact feed sent an invalid frame",
                    );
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
                        return;
                    }
                    HostFrame::Ping { at } => {
                        let pong = serde_json::json!({"type":"pong", "at":at}).to_string();
                        if !matches!(
                            tokio::time::timeout(
                                Duration::from_secs(10),
                                socket.send(Message::Text(pong.into()))
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                    _ => {
                        fail(
                            "not_available",
                            "The remote artifact feed sent an unexpected frame",
                        );
                        return;
                    }
                }
            }
            Message::Ping(data) => match socket.send(Message::Pong(data)).await {
                Ok(()) => {}
                Err(_) => break,
            },
            Message::Close(_) => break,
            _ => {}
        }
    }
    fail("not_available", "The remote artifact feed disconnected");
}
