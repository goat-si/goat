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
    /// The peer answered that its Memory Sync is off, or that this machine may not sync with it.
    Refused(String),
    Failed(String),
}

/// Validates that an outbound Pen 2 memory sync target is a bound, trusted personal peer.
///
/// Fails closed whenever `access` is absent, `pen_node_id` / `expected_device_id` is empty or
/// whitespace-only, or [`crate::ws::peer::PeerAccess::peer_may`] denies
/// [`crate::ws::peer::PeerCapability::MemorySync`] (`Worker`, `Voter`, `Phone`, self,
/// non-members, and revoked peers).
pub fn is_trusted_outbound_memory_peer(
    access: Option<&crate::ws::peer::PeerAccess>,
    pen_node_id: &str,
    expected_device_id: &str,
) -> bool {
    if pen_node_id.trim().is_empty() || expected_device_id.trim().is_empty() {
        return false;
    }
    match access {
        Some(peer_access) => {
            peer_access.peer_may(pen_node_id, crate::ws::peer::PeerCapability::MemorySync)
        }
        None => false,
    }
}

/// Runs one complete bidirectional Pen 2 memory sync exchange on `socket` with bound peer
/// `(pen_node_id, expected_device_id, peer_name)`.
///
/// Production callers (`PenLinks::sync_memory_peer`) MUST call [`run_client_sync_round_trusted`]
/// with the host's live [`crate::ws::peer::PeerAccess`]. If `service` has a live `PeerAccess`
/// attached, this helper also enforces it fail-closed.
pub async fn run_client_sync_round<S>(
    socket: WebSocketStream<S>,
    service: &MemoryService,
    pen_node_id: &str,
    expected_device_id: &str,
    peer_name: &str,
) -> PeerSyncOutcome
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if let Some(access) = service.peer_access() {
        return run_client_sync_round_trusted(
            socket,
            service,
            &access,
            pen_node_id,
            expected_device_id,
            peer_name,
        )
        .await;
    }
    run_client_sync_round_inner(socket, service, pen_node_id, expected_device_id, peer_name).await
}

/// Runs one complete bidirectional Pen 2 memory sync exchange on `socket` with bound peer
/// `(pen_node_id, expected_device_id, peer_name)`, enforcing [`is_trusted_outbound_memory_peer`]
/// fail-closed against `access` before opening the protocol handshake or sending any frame.
pub async fn run_client_sync_round_trusted<S>(
    mut socket: WebSocketStream<S>,
    service: &MemoryService,
    access: &crate::ws::peer::PeerAccess,
    pen_node_id: &str,
    expected_device_id: &str,
    peer_name: &str,
) -> PeerSyncOutcome
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if !service.is_sync_enabled() {
        let _ = socket.close(None).await;
        return PeerSyncOutcome::Failed("memory sync is disabled".to_owned());
    }
    if !is_trusted_outbound_memory_peer(Some(access), pen_node_id, expected_device_id) {
        let _ = socket.close(None).await;
        return PeerSyncOutcome::Failed(
            "outbound memory sync refused: peer is not a trusted memory sync member".to_owned(),
        );
    }
    run_client_sync_round_inner(socket, service, pen_node_id, expected_device_id, peer_name).await
}

async fn run_client_sync_round_inner<S>(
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
        let _ = socket.close(None).await;
        return PeerSyncOutcome::Failed("memory sync is disabled".to_owned());
    }
    if pen_node_id.trim().is_empty() || expected_device_id.trim().is_empty() {
        let _ = socket.close(None).await;
        return PeerSyncOutcome::Failed(
            "outbound memory sync refused: peer identity must be non-empty".to_owned(),
        );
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
        let _ = service
            .set_peer_state(
                expected_device_id.to_owned(),
                Some(pen_node_id.to_owned()),
                Some(peer_name.to_owned()),
                MemorySyncPeerState::Error,
                Some("remote host does not advertise memory_sync/1".to_owned()),
            )
            .await;
        return PeerSyncOutcome::Unsupported;
    }

    // Peer passed trust enforcement and advertises memory_sync/1: register it for tombstone purge
    // progress (`N/M devices`) tracking even before the first ACK arrives.
    service.register_trusted_peer(expected_device_id);

    let Ok((local_device_id, local_vector, local_floor, local_snapshot_needed)) =
        service.sync_hello_state().await
    else {
        let msg = "failed to read local memory sync state".to_owned();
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
        expected_device_id,
        peer_name,
        &mut batch_counter,
        &mut outbound_caught_up,
        initial_actions,
    )
    .await
    {
        let _ = service
            .set_peer_state(
                expected_device_id.to_owned(),
                Some(pen_node_id.to_owned()),
                Some(peer_name.to_owned()),
                MemorySyncPeerState::Error,
                Some(err.clone()),
            )
            .await;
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
                let msg = "memory sync round timed out".to_owned();
                let _ = service
                    .set_peer_state(
                        expected_device_id.to_owned(),
                        Some(pen_node_id.to_owned()),
                        Some(peer_name.to_owned()),
                        MemorySyncPeerState::Error,
                        Some(msg.clone()),
                    )
                    .await;
                let _ = socket.close(None).await;
                return PeerSyncOutcome::Failed(msg);
            }
            msg = socket.next() => msg,
        };
        let Some(Ok(msg)) = next_msg else {
            break;
        };
        match msg {
            Message::Text(text) => {
                let Ok(frame) = serde_json::from_str::<MemorySyncFrame>(&text) else {
                    let msg = "unreadable memory sync frame".to_owned();
                    let _ = service
                        .set_peer_state(
                            expected_device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            MemorySyncPeerState::Error,
                            Some(msg.clone()),
                        )
                        .await;
                    let _ = socket.close(None).await;
                    return PeerSyncOutcome::Failed(msg);
                };
                if let MemorySyncFrame::Hello { ref device_id, .. } = frame {
                    if device_id != expected_device_id {
                        let msg = "memory sync Hello deviceId mismatch".to_owned();
                        let _ = service
                            .set_peer_state(
                                expected_device_id.to_owned(),
                                Some(pen_node_id.to_owned()),
                                Some(peer_name.to_owned()),
                                MemorySyncPeerState::Error,
                                Some(msg.clone()),
                            )
                            .await;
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
                        return PeerSyncOutcome::Failed(msg);
                    }
                    service.register_trusted_peer(device_id);
                }
                match &frame {
                    MemorySyncFrame::Ops {
                        has_more: false, ..
                    } => {
                        inbound_seen_or_idle = true;
                    }
                    MemorySyncFrame::SnapshotChunk {
                        seq, total_chunks, ..
                    } if seq + 1 >= *total_chunks => {
                        inbound_seen_or_idle = true;
                    }
                    MemorySyncFrame::Hello { vector, .. }
                    | MemorySyncFrame::Ack { vector, .. }
                    | MemorySyncFrame::SnapshotAck { vector, .. } => {
                        // Inbound is idle only when our local vector already dominates the peer's
                        // vector (an Ack for our outbound batch does not mean the peer has no
                        // remaining ops to send us!).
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
                let hello_peer_vec = match &frame {
                    MemorySyncFrame::Hello {
                        device_id, vector, ..
                    } => Some((device_id.clone(), vector.clone())),
                    _ => None,
                };
                let actions = session.on_frame(frame);
                if let Some((peer_dev, peer_vec)) = hello_peer_vec
                    && !actions.iter().any(|a| {
                        matches!(a, SyncAction::PeerAcked { .. } | SyncAction::Fail { .. })
                    })
                {
                    let _ = service
                        .record_peer_ack(
                            peer_dev,
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            peer_vec,
                        )
                        .await;
                }
                if let Err(err) = execute_client_actions(
                    &mut socket,
                    service,
                    &mut session,
                    pen_node_id,
                    expected_device_id,
                    peer_name,
                    &mut batch_counter,
                    &mut outbound_caught_up,
                    actions,
                )
                .await
                {
                    let _ = service
                        .set_peer_state(
                            expected_device_id.to_owned(),
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            MemorySyncPeerState::Error,
                            Some(err.clone()),
                        )
                        .await;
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
    if session.peer_device_id().is_none() || !(outbound_caught_up && inbound_seen_or_idle) {
        let msg = if session.peer_device_id().is_none() {
            "peer closed before memory sync handshake completed".to_owned()
        } else {
            "memory sync stream closed before convergence".to_owned()
        };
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
    expected_device_id: &str,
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
                let peer_vector = vector.clone();
                let new_vec = service
                    .apply_snapshot(files, forgotten_lines, vector, is_final)
                    .await
                    .map_err(|e| e.to_string())?;
                if is_final {
                    let peer_dev = session
                        .peer_device_id()
                        .unwrap_or(expected_device_id)
                        .to_owned();
                    let _ = service
                        .record_peer_ack(
                            peer_dev,
                            Some(pen_node_id.to_owned()),
                            Some(peer_name.to_owned()),
                            peer_vector,
                        )
                        .await;
                    for next in session.snapshot_applied(snapshot_id, new_vec) {
                        queue.push_back(next);
                    }
                    for next in session.notify_local_write() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use crate::ws::peer::{PeerAccess, PeerRole};

    fn test_access_with_members(members: &[&str]) -> std::sync::Arc<PeerAccess> {
        let access = PeerAccess::new("self-node");
        let set: BTreeSet<String> = members.iter().map(|s| (*s).to_owned()).collect();
        access.set_members(set);
        access
    }

    #[test]
    fn outbound_trust_gate_allows_only_bound_full_peers_and_rejects_narrower_or_revoked() {
        let access = test_access_with_members(&[
            "peer-node",
            "worker-node",
            "voter-node",
            "phone-node",
            "revoked-peer",
        ]);
        access.set_member_role("peer-node", PeerRole::Peer);
        access.set_member_role("worker-node", PeerRole::Worker);
        access.set_member_role("voter-node", PeerRole::Voter);
        access.set_member_role("phone-node", PeerRole::Phone);
        access.set_member_role("revoked-peer", PeerRole::Peer);
        access.revoke_member("revoked-peer");

        // Bound full Peer -> allowed.
        assert!(is_trusted_outbound_memory_peer(
            Some(&access),
            "peer-node",
            "dev-peer-1"
        ));

        // Narrower roles -> strictly refused.
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "worker-node",
            "dev-worker-1"
        ));
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "voter-node",
            "dev-voter-1"
        ));
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "phone-node",
            "dev-phone-1"
        ));

        // Revoked peer, self, or non-member -> refused.
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "revoked-peer",
            "dev-revoked-1"
        ));
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "self-node",
            "dev-self"
        ));
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "unknown-node",
            "dev-unknown"
        ));

        // Empty or whitespace IDs -> refused regardless of access handle.
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "",
            "dev-peer-1"
        ));
        assert!(!is_trusted_outbound_memory_peer(
            Some(&access),
            "peer-node",
            "   "
        ));
        assert!(!is_trusted_outbound_memory_peer(None, "", "dev-peer-1"));
        assert!(!is_trusted_outbound_memory_peer(None, "peer-node", " "));

        // Missing PeerAccess MUST fail closed (never treated as trusted).
        assert!(!is_trusted_outbound_memory_peer(
            None,
            "peer-node",
            "dev-peer-1"
        ));
    }

    #[tokio::test]
    async fn worker_role_bound_peer_receives_zero_memory_frames() {
        let dir = tempfile::tempdir().unwrap();
        let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true).unwrap();
        let _ = svc
            .write_file(goat2_memory::EditRequest {
                path: "USER.md".to_owned(),
                content: "- Secret personal preference that must never reach a worker.\n"
                    .to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "ui".to_owned(),
                source: None,
            })
            .await
            .unwrap();

        let access = test_access_with_members(&["worker-node"]);
        access.set_member_role("worker-node", PeerRole::Worker);

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server_io).await.unwrap();
            let mut received_text = 0usize;
            while let Some(Ok(msg)) = ws.next().await {
                if matches!(msg, Message::Text(_)) {
                    received_text += 1;
                }
                if matches!(msg, Message::Close(_)) {
                    break;
                }
            }
            received_text
        });

        let (client_ws, _) = tokio_tungstenite::client_async("ws://goat2/mesh/memory", client_io)
            .await
            .unwrap();
        let outcome = run_client_sync_round_trusted(
            client_ws,
            &svc,
            &access,
            "worker-node",
            "dev-worker-1",
            "Worker Box",
        )
        .await;
        assert!(matches!(outcome, PeerSyncOutcome::Failed(_)), "{outcome:?}");
        let frames_sent_to_worker = server_task.await.unwrap();
        assert_eq!(
            frames_sent_to_worker, 0,
            "worker-role peer must receive zero memory frames"
        );
    }

    #[tokio::test]
    async fn bidirectional_client_sync_round_converges_both_directions_and_advances_tombstone_acks()
    {
        use axum::{Router, extract::WebSocketUpgrade, routing::get};
        use std::sync::Arc;
        use tokio::sync::watch;

        let dir_srv = tempfile::tempdir().unwrap();
        let dir_cli = tempfile::tempdir().unwrap();
        let srv = MemoryService::open(dir_srv.path().to_path_buf(), "home-mac", true, true)
            .expect("open server");
        let cli = MemoryService::open(dir_cli.path().to_path_buf(), "laptop-peer", true, true)
            .expect("open client");

        // Both sides have distinct pending local mutations before the sync round starts!
        srv.write_file(goat2_memory::EditRequest {
            path: "projects/from-server.md".to_owned(),
            content: "# Server Note\n- Delivered to client.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .unwrap();

        cli.write_file(goat2_memory::EditRequest {
            path: "projects/from-client.md".to_owned(),
            content: "# Client Note\n- Secret line silver-owl.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .unwrap();
        let cli_forget = cli
            .forget(goat2_memory::ForgetRequest {
                sentence: Some("silver-owl".to_owned()),
                actor: "ui".to_owned(),
                ..Default::default()
            })
            .await
            .unwrap();

        let srv_access = test_access_with_members(&["laptop-node"]);
        srv_access.set_member_role("laptop-node", PeerRole::Peer);
        let cli_access = test_access_with_members(&["home-node"]);
        cli_access.set_member_role("home-node", PeerRole::Peer);

        let (_members_tx, members_rx) = watch::channel(BTreeSet::from(["laptop-node".to_owned()]));
        let peer_info = Arc::new(crate::ws::peer::Peer {
            node_id: "laptop-node".to_owned(),
            name: "Laptop".to_owned(),
        });
        let srv_machine = goat2_contracts::MachineRef {
            node_id: "home-mac".to_owned(),
            name: "Home Mac".to_owned(),
        };

        let srv_for_route = Arc::clone(&srv);
        let access_for_route = Arc::clone(&srv_access);
        let peer_for_route = Arc::clone(&peer_info);
        let app = Router::new().route(
            "/mesh/memory",
            get(move |ws: WebSocketUpgrade| {
                let srv = Arc::clone(&srv_for_route);
                let access = Arc::clone(&access_for_route);
                let members = members_rx.clone();
                let peer = Arc::clone(&peer_for_route);
                let machine = srv_machine.clone();
                async move {
                    ws.on_upgrade(move |socket| {
                        super::super::peer::serve_peer_memory_connection(
                            socket,
                            srv,
                            access,
                            members,
                            peer,
                            machine,
                            Some("laptop-peer".to_owned()),
                        )
                    })
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/mesh/memory"))
            .await
            .unwrap();
        let outcome = run_client_sync_round_trusted(
            ws_stream,
            &cli,
            &cli_access,
            "home-node",
            "home-mac",
            "Home Mac",
        )
        .await;
        assert_eq!(outcome, PeerSyncOutcome::Synced);

        tokio::time::sleep(Duration::from_millis(50)).await;
        server_task.abort();

        // Client MUST have received server's file (not prematurely disconnected on Ack!).
        let doc_on_cli = cli
            .read_file("projects/from-server.md".to_owned(), false)
            .await
            .expect("client must receive server's pending ops");
        assert!(doc_on_cli.content.contains("Delivered to client."));

        // Client's tombstone progress MUST show 2/2 devices ACKed!
        let cli_progress = cli.tombstone_purge_progress();
        let entry = cli_progress
            .iter()
            .find(|p| p.tombstone_id == cli_forget.tombstone_id)
            .expect("client tracks its forget tombstone");
        assert_eq!(entry.total_devices, 2);
        assert_eq!(entry.acked_devices.len(), 2);
        assert!(entry.pending_devices.is_empty());
    }
}
