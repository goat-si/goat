//! Requests and answers on an open peer stream (phase 2).

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, ThreadId};
use goat2_host_api::{ErrorCode, SurfaceResult};
use goat2_host_kit::util::new_id;
use tokio_tungstenite::tungstenite::Message;

use super::{BrainStamp, PeerRpcClient};
use crate::rpc::{PeerRpcBody, PeerRpcRequest, PeerRpcResponse, WITHHELD};

/// One request and its answer on an open `PeerRpcClient` by `deadline` (the stream stays open, so
/// a caller can send several in a row). Post-send failures return `host_unavailable` (uncertain
/// outcome).
pub async fn rpc_round_trip(
    client: &mut PeerRpcClient,
    body: PeerRpcBody,
    deadline: tokio::time::Instant,
) -> Result<PeerRpcResponse, SurfaceResult> {
    rpc_round_trip_with_id(client, body, deadline, new_id("rpc"), None).await
}

/// [rpc_round_trip] with its request id. `fence` (a send fence) is dropped once the request is
/// written or could not be: never held while the peer answers (Spot-Check P1 #15).
pub async fn rpc_round_trip_with_id(
    client: &mut PeerRpcClient,
    mut body: PeerRpcBody,
    deadline: tokio::time::Instant,
    req_id: String,
    fence: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
) -> Result<PeerRpcResponse, SurfaceResult> {
    // The other machine cannot say which model reads the text or remember what it holds.
    let holds_data = |thread: &ThreadId| client.workspace_data.as_ref().is_none_or(|f| f(thread));
    if body.sends_text_of().is_some_and(holds_data) && !body.withhold_report_text(WITHHELD) {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "This chat holds Google Workspace data, which stays on this machine, so nothing was sent.",
            false,
        ));
    }
    // This RPC owns its socket exclusively for the duration of this mutable borrow.
    let commits_read = matches!(&body, PeerRpcBody::UiThreadPanel { frame, .. } if matches!(frame.as_ref(), goat2_contracts::ClientFrame::VcsCommits { .. }));
    // An agent write carries the stamp its dispatch path took after the caller's write fence.
    let brain_fence = if body.is_agent_write() {
        match &client.brain {
            BrainStamp::Unstamped => {
                return Err(SurfaceResult::err(
                    ErrorCode::Internal,
                    "unfenced_dispatch",
                    "this write to another machine was not checked against the Pool's brain fence, so nothing was sent",
                    false,
                ));
            }
            BrainStamp::NotGated => None,
            BrainStamp::Fenced(fence) => Some(fence.clone()),
        }
    } else {
        None
    };
    let frame = PeerRpcRequest {
        req_id: req_id.clone(),
        body,
        brain_fence,
    };
    let text = serde_json::to_string(&frame).map_err(|e| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            format!("Failed to encode peer RPC request: {e}"),
            false,
        )
    })?;
    if text.len() > goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "Peer RPC request exceeds maximum frame size",
            false,
        ));
    }
    let peer_name = client.peer_name.clone();

    tokio::time::timeout_at(deadline, client.socket.send(Message::Text(text.into())))
        .await
        .map_err(|_| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "host_unavailable",
                format!("Timed out sending RPC to peer '{peer_name}'"),
                true,
            )
        })?
        .map_err(|e| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "host_unavailable",
                format!("Failed sending RPC to peer '{peer_name}': {e}"),
                true,
            )
        })?;
    drop(fence);

    let response = loop {
        let next = tokio::time::timeout_at(deadline, client.socket.next())
            .await
            .map_err(|_| {
                SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "host_unavailable",
                    format!("Timed out waiting for RPC response from peer '{peer_name}'"),
                    true,
                )
            })?;
        match next {
            Some(Ok(Message::Text(text))) => {
                if let Ok(HostFrame::Ping { at }) = serde_json::from_str::<HostFrame>(&text) {
                    let pong = serde_json::to_string(&goat2_contracts::ClientFrame::Pong { at })
                        .unwrap_or_default();
                    let _ = tokio::time::timeout_at(
                        deadline,
                        client.socket.send(Message::Text(pong.into())),
                    )
                    .await;
                    continue;
                }
                let parsed: PeerRpcResponse = serde_json::from_str(&text).map_err(|e| {
                    SurfaceResult::err(
                        ErrorCode::Internal,
                        "remote_error",
                        format!("Invalid RPC response from peer '{peer_name}': {e}"),
                        true,
                    )
                })?;
                if parsed.req_id == req_id {
                    break parsed;
                }
                if old_peer_rejected_commits(commits_read, &parsed) {
                    break PeerRpcResponse::err(
                        req_id,
                        ErrorCode::FailedPrecondition,
                        "unsupported",
                        "The remote host does not support commit lists; update it to use this feature",
                        false,
                    );
                }
            }
            Some(Ok(Message::Ping(payload))) => {
                let _ =
                    tokio::time::timeout_at(deadline, client.socket.send(Message::Pong(payload)))
                        .await;
            }
            Some(Ok(Message::Pong(_))) => {}
            Some(Ok(Message::Close(_))) | None => {
                return Err(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "host_unavailable",
                    format!("Peer '{peer_name}' closed the RPC stream before answering"),
                    true,
                ));
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => {
                return Err(SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "host_unavailable",
                    format!("Peer '{peer_name}' RPC transport error: {e}"),
                    true,
                ));
            }
        }
    };
    Ok(response)
}

fn old_peer_rejected_commits(commits_read: bool, response: &PeerRpcResponse) -> bool {
    commits_read
        && response.req_id.is_empty()
        && !response.ok
        && response
            .error
            .as_ref()
            .is_some_and(|e| e.code == ErrorCode::InvalidRequest && e.reason == "bad_frame")
}

/// Phase 2 (send + wait): send one `PeerRpcBody` on an already-handshaked `PeerRpcClient` under its
/// single overall deadline, then close the stream. Post-send failures return `host_unavailable`
/// (uncertain outcome).
pub async fn send_peer_rpc(
    client: PeerRpcClient,
    body: PeerRpcBody,
) -> Result<(PeerRpcResponse, String, String), SurfaceResult> {
    send_peer_rpc_releasing(client, body, None).await
}

/// [send_peer_rpc] that drops `fence` once the request is written ([rpc_round_trip_with_id]).
pub async fn send_peer_rpc_releasing(
    mut client: PeerRpcClient,
    body: PeerRpcBody,
    fence: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
) -> Result<(PeerRpcResponse, String, String), SurfaceResult> {
    let (deadline, req_id) = (client.deadline, new_id("rpc"));
    let response = rpc_round_trip_with_id(&mut client, body, deadline, req_id, fence).await?;
    // Bounded close so a stalled peer can never hang post-response teardown.
    let close_at = (tokio::time::Instant::now() + Duration::from_millis(500)).min(deadline);
    let _ = tokio::time::timeout_at(close_at, client.socket.close(None)).await;
    Ok((response, client.peer_node_id, client.peer_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_peer_commit_refusal_is_scoped_to_empty_id_bad_frame() {
        let refusal = PeerRpcResponse::err(
            String::new(),
            ErrorCode::InvalidRequest,
            "bad_frame",
            "Invalid peer RPC request",
            false,
        );
        assert!(old_peer_rejected_commits(true, &refusal));
        assert!(!old_peer_rejected_commits(false, &refusal));
        let other_id = PeerRpcResponse::err(
            "other".into(),
            ErrorCode::InvalidRequest,
            "bad_frame",
            "Invalid peer RPC request",
            false,
        );
        assert!(!old_peer_rejected_commits(true, &other_id));
        let other_error =
            PeerRpcResponse::err(String::new(), ErrorCode::Unavailable, "busy", "busy", true);
        assert!(!old_peer_rejected_commits(true, &other_error));
    }
}
