//! Client-side (initiator) Pen 2 `/mesh/memory` sync runner.
//!
//! Runs a full bidirectional sync round over an authenticated Pen 2 WebSocket stream opened by
//! `pen_links.rs` (verifying `mesh_hello` + bound `device_id` + `memory_sync/1` capability).

use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{MemorySyncFrame, MemorySyncPeerState};
use goat2_mesh::memory_sync::{
    MAX_BATCH_BYTES, MAX_OPS_PER_BATCH, MESH_CAP_MEMORY_SYNC, MemorySyncSession, SyncAction,
    SyncRole,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::remote_links::{HelloCheck, read_hello};

use super::service::MemoryService;

const SNAPSHOT_CHUNK_BYTES: usize = 512 * 1024;
const SYNC_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Outcome of one outbound Pen 2 memory sync round with a bound peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerSyncOutcome {
    Synced,
    Unsupported,
    Failed(String),
}

/// Runs one complete bidirectional Pen 2 memory sync exchange on `socket` with bound peer
/// `(pen_node_id, expected_device_id, peer_name)`.
pub async fn run_client_sync_round<S>(
    mut socket: WebSocketStream<S>,
    service: &MemoryService,
    pen_node_id: &str,
    expected_device_id: &str,
    peer_name: &str,
) -> PeerSyncOutcome
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if !service.is_sync_enabled() {
        return PeerSyncOutcome::Failed("memory sync is disabled".to_owned());
    }
    let _ = service
        .set_peer_state(
            expected_device_id.to_owned(),
            Some(pen_node_id.to_owned()),
            Some(peer_name.to_owned()),
            MemorySyncPeerState::Connecting,
            None,
        )
        .await;

    // 1. Verify GOAT 2 mesh_hello and device binding before exchanging any memory frame.
    let check = HelloCheck {
        expect_device: Some(expected_device_id.to_owned()),
    };
    let hello = match read_hello(&mut socket, &check).await {
        Ok(h) => h,
        Err(err) => {
            let msg = format!("peer hello failed: {err:?}");
            let _ = service
                .set_peer_state(
                    expected_device_id.to_owned(),
                    Some(pen_node_id.to_owned()),
                    Some(peer_name.to_owned()),
                    MemorySyncPeerState::Error,
                    Some(msg.clone()),
                )
                .await;
            return PeerSyncOutcome::Failed(msg);
        }
    };
    if !hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_MEMORY_SYNC)
    {
        return PeerSyncOutcome::Unsupported;
    }

    let Ok((local_device_id, local_vector, local_floor, local_snapshot_needed)) =
        service.sync_hello_state().await
    else {
        return PeerSyncOutcome::Failed("failed to read local memory sync state".to_owned());
    };

    let mut session = MemorySyncSession::new(local_device_id, SyncRole::Initiator);
    let mut batch_counter: u64 = 0;
    let mut outbound_caught_up = false;
    let mut inbound_seen_or_idle = false;

    let initial_actions = session.start(local_vector, local_floor, local_snapshot_needed);
    if let Err(err) = execute_client_actions(
        &mut socket,
        service,
        &mut session,
        pen_node_id,
        peer_name,
        &mut batch_counter,
        &mut outbound_caught_up,
        initial_actions,
    )
    .await
    {
        let _ = socket.close(None).await;
        return PeerSyncOutcome::Failed(err);
    }

    // Drive frames until both directions converge or the peer closes/errors.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if outbound_caught_up && inbound_seen_or_idle {
            break;
        }
        let next_msg = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let _ = socket.close(None).await;
                return PeerSyncOutcome::Failed("memory sync round timed out".to_owned());
            }
            msg = socket.next() => msg,
        };
        let Some(Ok(msg)) = next_msg else {
            break;
        };
        match msg {
            Message::Text(text) => {
                let Ok(frame) = serde_json::from_str::<MemorySyncFrame>(&text) else {
                    let _ = socket.close(None).await;
                    return PeerSyncOutcome::Failed("unreadable memory sync frame".to_owned());
                };
                if let MemorySyncFrame::Hello { ref device_id, .. } = frame
                    && device_id != expected_device_id
                {
                    let _ = send_client_frame(
                        &mut socket,
                        &MemorySyncFrame::SyncError {
                            code: "identity_mismatch".to_owned(),
                            message: "memory sync Hello deviceId does not match bound peer"
                                .to_owned(),
                        },
                    )
                    .await;
                    let _ = socket.close(None).await;
                    return PeerSyncOutcome::Failed(
                        "memory sync Hello deviceId mismatch".to_owned(),
                    );
                }
                match &frame {
                    MemorySyncFrame::Ops {
                        has_more: false, ..
                    }
                    | MemorySyncFrame::Ack { .. }
                    | MemorySyncFrame::SnapshotAck { .. } => {
                        inbound_seen_or_idle = true;
                    }
                    MemorySyncFrame::Hello { vector, .. } => {
                        // If peer has nothing newer than our local vector, inbound is already idle.
                        if let Ok((_, local_v, _, _)) = service.sync_hello_state().await
                            && vector
                                .entries
                                .iter()
                                .all(|(orig, seq)| local_v.get(orig) >= *seq)
                        {
                            inbound_seen_or_idle = true;
                        }
                    }
                    _ => {}
                }
                let actions = session.on_frame(frame);
                if let Err(err) = execute_client_actions(
                    &mut socket,
                    service,
                    &mut session,
                    pen_node_id,
                    peer_name,
                    &mut batch_counter,
                    &mut outbound_caught_up,
                    actions,
                )
                .await
                {
                    let _ = socket.close(None).await;
                    return PeerSyncOutcome::Failed(err);
                }
            }
            Message::Ping(payload) => {
                let _ = tokio::time::timeout(SYNC_IO_TIMEOUT, socket.send(Message::Pong(payload)))
                    .await;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    let _ = service
        .set_peer_state(
            expected_device_id.to_owned(),
            Some(pen_node_id.to_owned()),
            Some(peer_name.to_owned()),
            MemorySyncPeerState::CaughtUp,
            None,
        )
        .await;
    PeerSyncOutcome::Synced
}

async fn send_client_frame<S>(
    socket: &mut WebSocketStream<S>,
    frame: &MemorySyncFrame,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let text = serde_json::to_string(frame).map_err(|e| e.to_string())?;
    tokio::time::timeout(SYNC_IO_TIMEOUT, socket.send(Message::Text(text.into())))
        .await
        .map_err(|_| "write timeout".to_owned())?
        .map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn execute_client_actions<S>(
    socket: &mut WebSocketStream<S>,
    service: &MemoryService,
    session: &mut MemorySyncSession,
    pen_node_id: &str,
    peer_name: &str,
    batch_counter: &mut u64,
    outbound_caught_up: &mut bool,
    initial: Vec<SyncAction>,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut queue: VecDeque<SyncAction> = initial.into();
    while let Some(action) = queue.pop_front() {
        match action {
            SyncAction::SendFrame(frame) => {
                send_client_frame(socket, &frame).await?;
            }
            SyncAction::ApplyOps { batch_id, ops, .. } => {
                let (_, new_vec) = service
                    .apply_remote_ops(ops)
                    .await
                    .map_err(|e| e.to_string())?;
                for next in session.ops_applied(batch_id, new_vec) {
                    queue.push_back(next);
                }
            }
            SyncAction::ApplySnapshotChunk {
                snapshot_id,
                seq,
                total_chunks,
                files,
                forgotten_lines,
                vector,
            } => {
                let is_final = seq + 1 >= total_chunks;
                let new_vec = service
                    .apply_snapshot(files, forgotten_lines, vector, is_final)
                    .await
                    .map_err(|e| e.to_string())?;
                if is_final {
                    for next in session.snapshot_applied(snapshot_id, new_vec) {
                        queue.push_back(next);
                    }
                }
            }
            SyncAction::PeerAcked {
                peer_device_id,
                vector,
            } => {
                let _ = service
                    .record_peer_ack(
                        peer_device_id,
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        vector,
                    )
                    .await;
            }
            SyncAction::NeedNextOpsBatch {
                peer_device_id,
                peer_vector,
            } => {
                let _ = service
                    .set_peer_state(
                        peer_device_id,
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        MemorySyncPeerState::Syncing,
                        None,
                    )
                    .await;
                let (ops, has_more) = service
                    .ops_since(peer_vector, MAX_OPS_PER_BATCH, MAX_BATCH_BYTES)
                    .await
                    .map_err(|e| e.to_string())?;
                *batch_counter = batch_counter.saturating_add(1);
                let batch_id = format!("cli-b{}", *batch_counter);
                for next in session.send_ops_batch(batch_id, ops, has_more) {
                    queue.push_back(next);
                }
            }
            SyncAction::NeedSnapshot { peer_device_id, .. } => {
                let _ = service
                    .set_peer_state(
                        peer_device_id,
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        MemorySyncPeerState::SnapshotRequired,
                        None,
                    )
                    .await;
                let chunks = service
                    .build_snapshot(SNAPSHOT_CHUNK_BYTES)
                    .await
                    .map_err(|e| e.to_string())?;
                let total = chunks.len().max(1) as u32;
                *batch_counter = batch_counter.saturating_add(1);
                let snapshot_id = format!("cli-snap-{}", *batch_counter);
                if chunks.is_empty() {
                    let (_, vec, _, _) = service
                        .sync_hello_state()
                        .await
                        .map_err(|e| e.to_string())?;
                    for next in
                        session.send_snapshot_chunk(snapshot_id, 0, 1, Vec::new(), Vec::new(), vec)
                    {
                        queue.push_back(next);
                    }
                } else {
                    for (idx, chunk) in chunks.into_iter().enumerate() {
                        for next in session.send_snapshot_chunk(
                            snapshot_id.clone(),
                            idx as u32,
                            total,
                            chunk.files,
                            chunk.forgotten_lines,
                            chunk.vector,
                        ) {
                            queue.push_back(next);
                        }
                    }
                }
            }
            SyncAction::CaughtUp { peer_device_id } => {
                *outbound_caught_up = true;
                let _ = service
                    .set_peer_state(
                        peer_device_id,
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        MemorySyncPeerState::CaughtUp,
                        None,
                    )
                    .await;
            }
            SyncAction::Fail { code, message } => {
                let err = format!("{code}: {message}");
                if let Some(peer_dev) = session.peer_device_id().map(str::to_owned) {
                    let _ = service
                        .set_peer_state(
                            peer_dev,
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            MemorySyncPeerState::Error,
                            Some(err.clone()),
                        )
                        .await;
                }
                return Err(err);
            }
        }
    }
    Ok(())
}
