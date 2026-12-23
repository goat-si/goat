//! Authenticated Pen 2 `/mesh/memory` server-side WebSocket stream handler.
//!
//! Mounted ONLY on the Pen 2 peer router (`ws/peer.rs`, never on the UI listener) and gated on
//! BOTH `HostSettings::memory_sync_enabled` and `PeerAccess::peer_may(node_id, MemorySync)`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MemorySyncFrame, MemorySyncPeerState};
use goat2_mesh::memory_sync::{
    MAX_BATCH_BYTES, MAX_OPS_PER_BATCH, MemorySyncSession, SyncAction, SyncRole,
};
use tokio::sync::watch;

use crate::ws::peer::{Peer, PeerAccess, PeerCapability, this_hello};

use super::service::{MemoryService, SyncTrigger};

const SNAPSHOT_CHUNK_BYTES: usize = 512 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

/// Returns `true` ONLY when the peer is an active, non-revoked mesh member authorized for
/// [`PeerCapability::MemorySync`] (which allows exclusively [`crate::ws::peer::PeerRole::Peer`]
/// and strictly denies `Worker`, `Voter`, `Phone`, self, non-members, and revoked peers), and
/// any bound `expected_device_id` is non-empty.
pub fn is_trusted_memory_peer(
    access: &PeerAccess,
    node_id: &str,
    expected_device_id: Option<&str>,
) -> bool {
    if node_id.trim().is_empty() {
        return false;
    }
    if expected_device_id.is_some_and(|d| d.trim().is_empty()) {
        return false;
    }
    access.peer_may(node_id, PeerCapability::MemorySync)
}

/// Runs the server-side Pen 2 memory sync session over an upgraded peer WebSocket.
pub async fn serve_peer_memory_connection(
    mut socket: WebSocket,
    service: Arc<MemoryService>,
    access: Arc<PeerAccess>,
    mut members: watch::Receiver<BTreeSet<String>>,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    expected_device_id: Option<String>,
) {
    if !service.is_sync_enabled()
        || !is_trusted_memory_peer(&access, &peer.node_id, expected_device_id.as_deref())
    {
        let _ = socket.close().await;
        return;
    }

    service.note_peer_session(&peer.node_id);
    if let Some(ref bound_dev) = expected_device_id {
        service.register_trusted_peer(bound_dev);
    }

    // 1. Send GOAT 2 peer mesh_hello first (same handshake convention as /mesh/cards & /mesh/rpc).
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    if tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Text(hello_text.into())))
        .await
        .is_err()
    {
        return;
    }

    let Ok((local_device_id, local_vector, local_floor, local_snapshot_needed)) =
        service.sync_hello_state().await
    else {
        let _ = socket.close().await;
        return;
    };

    let mut session = MemorySyncSession::new(local_device_id, SyncRole::Responder);
    let mut triggers = service.subscribe_sync_triggers();
    let mut batch_counter: u64 = 0;

    let initial_actions = session.start(local_vector, local_floor, local_snapshot_needed);
    if !execute_actions(
        &mut socket,
        &service,
        &mut session,
        &peer,
        &mut batch_counter,
        initial_actions,
    )
    .await
    {
        let _ = socket.close().await;
        return;
    }

    loop {
        tokio::select! {
            incoming = socket.next() => {
                let Some(Ok(msg)) = incoming else { break };
                match msg {
                    Message::Text(text) => {
                        let Ok(frame) = serde_json::from_str::<MemorySyncFrame>(&text) else {
                            let err = MemorySyncFrame::SyncError {
                                code: "bad_frame".to_owned(),
                                message: "unreadable memory sync frame".to_owned(),
                            };
                            let _ = send_sync_frame(&mut socket, &err).await;
                            break;
                        };
                        if let MemorySyncFrame::Hello { ref device_id, .. } = frame {
                            if device_id.trim().is_empty() {
                                let err = MemorySyncFrame::SyncError {
                                    code: "identity_mismatch".to_owned(),
                                    message: "memory sync Hello deviceId must be non-empty"
                                        .to_owned(),
                                };
                                let _ = send_sync_frame(&mut socket, &err).await;
                                break;
                            }
                            if let Some(ref bound_dev) = expected_device_id
                                && device_id != bound_dev
                            {
                                let err = MemorySyncFrame::SyncError {
                                    code: "identity_mismatch".to_owned(),
                                    message: "memory sync Hello deviceId does not match bound Pen peer".to_owned(),
                                };
                                let _ = send_sync_frame(&mut socket, &err).await;
                                break;
                            }
                            service.register_trusted_peer(device_id);
                        }
                        let hello_peer_vec = match &frame {
                            MemorySyncFrame::Hello {
                                device_id, vector, ..
                            } => Some((device_id.clone(), vector.clone())),
                            _ => None,
                        };
                        let actions = session.on_frame(frame);
                        if let Some((peer_dev, peer_vec)) = hello_peer_vec
                            && !actions
                                .iter()
                                .any(|a| matches!(a, SyncAction::PeerAcked { .. } | SyncAction::Fail { .. }))
                        {
                            let _ = service
                                .record_peer_ack(
                                    peer_dev,
                                    Some(peer.node_id.clone()),
                                    Some(peer.name.clone()),
                                    peer_vec,
                                )
                                .await;
                        }
                        if !execute_actions(&mut socket, &service, &mut session, &peer, &mut batch_counter, actions).await {
                            break;
                        }
                    }
                    Message::Ping(payload) => {
                        let sent = tokio::time::timeout(
                            WRITE_TIMEOUT,
                            socket.send(Message::Pong(payload)),
                        )
                        .await;
                        if !matches!(sent, Ok(Ok(()))) {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            trigger = triggers.recv() => {
                if !service.is_sync_enabled() {
                    break;
                }
                match trigger {
                    Ok(SyncTrigger::LocalWrite | SyncTrigger::SyncNow { .. }) => {
                        let actions = session.notify_local_write();
                        if !execute_actions(&mut socket, &service, &mut session, &peer, &mut batch_counter, actions).await {
                            break;
                        }
                    }
                    Ok(SyncTrigger::PeerSession { .. }) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let actions = session.notify_local_write();
                        if !execute_actions(&mut socket, &service, &mut session, &peer, &mut batch_counter, actions).await {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            changed = members.changed() => {
                if changed.is_err()
                    || !is_trusted_memory_peer(
                        &access,
                        &peer.node_id,
                        expected_device_id.as_deref(),
                    )
                {
                    tracing::info!(node = %peer.node_id, "peer lost memory_sync access; closing stream");
                    break;
                }
            }
        }
    }

    if let Some(peer_dev) = session.peer_device_id().map(str::to_owned) {
        let _ = service
            .set_peer_state(
                peer_dev,
                Some(peer.node_id.clone()),
                Some(peer.name.clone()),
                MemorySyncPeerState::Idle,
                None,
            )
            .await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
}

async fn send_sync_frame(socket: &mut WebSocket, frame: &MemorySyncFrame) -> bool {
    let Ok(text) = serde_json::to_string(frame) else {
        return false;
    };
    matches!(
        tokio::time::timeout(WRITE_TIMEOUT, socket.send(Message::Text(text.into()))).await,
        Ok(Ok(()))
    )
}

async fn execute_actions(
    socket: &mut WebSocket,
    service: &MemoryService,
    session: &mut MemorySyncSession,
    peer: &Peer,
    batch_counter: &mut u64,
    initial: Vec<SyncAction>,
) -> bool {
    let mut queue: std::collections::VecDeque<SyncAction> = initial.into();
    while let Some(action) = queue.pop_front() {
        match action {
            SyncAction::SendFrame(frame) => {
                if !send_sync_frame(socket, &frame).await {
                    return false;
                }
            }
            SyncAction::ApplyOps { batch_id, ops, .. } => {
                match service.apply_remote_ops(ops).await {
                    Ok((_, new_vec)) => {
                        for next in session.ops_applied(batch_id, new_vec) {
                            queue.push_back(next);
                        }
                    }
                    Err(err) => {
                        let frame = MemorySyncFrame::SyncError {
                            code: "apply_failed".to_owned(),
                            message: err.to_string(),
                        };
                        let _ = send_sync_frame(socket, &frame).await;
                        return false;
                    }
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
                match service
                    .apply_snapshot(files, forgotten_lines, vector, is_final)
                    .await
                {
                    Ok(new_vec) => {
                        if is_final {
                            if let Some(peer_dev) = session.peer_device_id().map(str::to_owned) {
                                let _ = service
                                    .record_peer_ack(
                                        peer_dev,
                                        Some(peer.node_id.clone()),
                                        Some(peer.name.clone()),
                                        peer_vector,
                                    )
                                    .await;
                            }
                            for next in session.snapshot_applied(snapshot_id, new_vec) {
                                queue.push_back(next);
                            }
                            for next in session.notify_local_write() {
                                queue.push_back(next);
                            }
                        }
                    }
                    Err(err) => {
                        let frame = MemorySyncFrame::SyncError {
                            code: "snapshot_apply_failed".to_owned(),
                            message: err.to_string(),
                        };
                        let _ = send_sync_frame(socket, &frame).await;
                        return false;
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
                        Some(peer.node_id.clone()),
                        Some(peer.name.clone()),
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
                        Some(peer.node_id.clone()),
                        Some(peer.name.clone()),
                        MemorySyncPeerState::Syncing,
                        None,
                    )
                    .await;
                match service
                    .ops_since(peer_vector, MAX_OPS_PER_BATCH, MAX_BATCH_BYTES)
                    .await
                {
                    Ok((ops, has_more)) => {
                        *batch_counter = batch_counter.saturating_add(1);
                        let batch_id = format!("srv-b{}", *batch_counter);
                        for next in session.send_ops_batch(batch_id, ops, has_more) {
                            queue.push_back(next);
                        }
                    }
                    Err(err) => {
                        let frame = MemorySyncFrame::SyncError {
                            code: "ops_read_failed".to_owned(),
                            message: err.to_string(),
                        };
                        let _ = send_sync_frame(socket, &frame).await;
                        return false;
                    }
                }
            }
            SyncAction::NeedSnapshot { peer_device_id, .. } => {
                let _ = service
                    .set_peer_state(
                        peer_device_id,
                        Some(peer.node_id.clone()),
                        Some(peer.name.clone()),
                        MemorySyncPeerState::SnapshotRequired,
                        None,
                    )
                    .await;
                match service.build_snapshot(SNAPSHOT_CHUNK_BYTES).await {
                    Ok(chunks) => {
                        let total = chunks.len().max(1) as u32;
                        *batch_counter = batch_counter.saturating_add(1);
                        let snapshot_id = format!("srv-snap-{}", *batch_counter);
                        if chunks.is_empty() {
                            if let Ok((_, vec, _, _)) = service.sync_hello_state().await {
                                for next in session.send_snapshot_chunk(
                                    snapshot_id,
                                    0,
                                    1,
                                    Vec::new(),
                                    Vec::new(),
                                    vec,
                                ) {
                                    queue.push_back(next);
                                }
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
                    Err(err) => {
                        let frame = MemorySyncFrame::SyncError {
                            code: "snapshot_build_failed".to_owned(),
                            message: err.to_string(),
                        };
                        let _ = send_sync_frame(socket, &frame).await;
                        return false;
                    }
                }
            }
            SyncAction::CaughtUp { peer_device_id } => {
                let _ = service
                    .set_peer_state(
                        peer_device_id,
                        Some(peer.node_id.clone()),
                        Some(peer.name.clone()),
                        MemorySyncPeerState::CaughtUp,
                        None,
                    )
                    .await;
            }
            SyncAction::Fail { code, message } => {
                tracing::warn!(node = %peer.node_id, %code, %message, "memory sync peer session failed");
                if let Some(peer_dev) = session.peer_device_id().map(str::to_owned) {
                    let _ = service
                        .set_peer_state(
                            peer_dev,
                            Some(peer.node_id.clone()),
                            Some(peer.name.clone()),
                            MemorySyncPeerState::Error,
                            Some(format!("{code}: {message}")),
                        )
                        .await;
                }
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::peer::PeerRole;

    fn test_access_with_members(members: &[&str]) -> Arc<PeerAccess> {
        let access = PeerAccess::new("self-node");
        let set: BTreeSet<String> = members.iter().map(|s| (*s).to_owned()).collect();
        access.set_members(set);
        access
    }

    #[test]
    fn trusted_memory_peer_allows_bound_full_peer_only() {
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

        // Bound PeerRole::Peer in mesh -> trusted.
        assert!(is_trusted_memory_peer(
            &access,
            "peer-node",
            Some("dev-peer-1")
        ));

        // Narrower roles -> strictly refused even when bound.
        assert!(!is_trusted_memory_peer(
            &access,
            "worker-node",
            Some("dev-worker-1")
        ));
        assert!(!is_trusted_memory_peer(
            &access,
            "voter-node",
            Some("dev-voter-1")
        ));
        assert!(!is_trusted_memory_peer(
            &access,
            "phone-node",
            Some("dev-phone-1")
        ));

        // Revoked full peer -> refused.
        assert!(!is_trusted_memory_peer(
            &access,
            "revoked-peer",
            Some("dev-revoked-1")
        ));

        // First-contact PeerRole::Peer (before device_id is bound locally) is allowed;
        // blank/whitespace expected_device_id is rejected.
        assert!(is_trusted_memory_peer(&access, "peer-node", None));
        assert!(!is_trusted_memory_peer(&access, "peer-node", Some("   ")));

        // Self, empty node_id, or non-member -> refused.
        assert!(!is_trusted_memory_peer(
            &access,
            "self-node",
            Some("dev-self")
        ));
        assert!(!is_trusted_memory_peer(&access, "", Some("dev-peer-1")));
        assert!(!is_trusted_memory_peer(
            &access,
            "unknown-node",
            Some("dev-unknown")
        ));
    }

    #[tokio::test]
    async fn peer_handshake_registers_trusted_peer_and_tracks_tombstone_purge_progress() {
        use axum::{Router, extract::WebSocketUpgrade, routing::get};

        let dir_srv = tempfile::tempdir().unwrap();
        let dir_cli = tempfile::tempdir().unwrap();
        let srv = MemoryService::open(dir_srv.path().to_path_buf(), "home-mac", true, true)
            .expect("open server");
        let cli = MemoryService::open(dir_cli.path().to_path_buf(), "laptop-peer", true, true)
            .expect("open client");

        // Write a fact on server and sync it to client first (round 1), then forget on server and
        // sync the Forget op incrementally (round 2) so both sides track 2/2 tombstone purge ACKs.
        srv.write_file(goat2_memory::EditRequest {
            path: "projects/alpha.md".to_owned(),
            content: "# Alpha\n- Secret codename obsidian-fox.\n".to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .unwrap();

        let srv_access = test_access_with_members(&["laptop-node"]);
        srv_access.set_member_role("laptop-node", PeerRole::Peer);
        let cli_access = test_access_with_members(&["home-node"]);
        cli_access.set_member_role("home-node", PeerRole::Peer);

        let (_members_tx, members_rx) = watch::channel(BTreeSet::from(["laptop-node".to_owned()]));
        let peer_info = Arc::new(Peer {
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
                        serve_peer_memory_connection(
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

        // Round 1: initial handshake auto-registers the trusted peer on both sides and syncs alpha.md.
        let (ws_stream_1, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/mesh/memory"))
            .await
            .unwrap();
        let outcome_1 = super::super::links::run_client_sync_round_trusted(
            ws_stream_1,
            &cli,
            &cli_access,
            "home-node",
            "home-mac",
            "Home Mac",
        )
        .await;
        assert_eq!(outcome_1, super::super::links::PeerSyncOutcome::Synced);
        assert!(
            cli.read_file("projects/alpha.md".to_owned(), false)
                .await
                .is_ok()
        );

        // Forget on server -> before round 2, server MUST show 1/2 devices (laptop-peer pending)!
        let forget_res = srv
            .forget(goat2_memory::ForgetRequest {
                sentence: Some("obsidian-fox".to_owned()),
                actor: "ui".to_owned(),
                ..Default::default()
            })
            .await
            .unwrap();
        let before = srv.tombstone_purge_progress();
        let before_entry = before
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("server tracks tombstone before round 2");
        assert_eq!(before_entry.total_devices, 2);
        assert_eq!(before_entry.acked_devices, vec!["home-mac".to_owned()]);
        assert_eq!(before_entry.pending_devices, vec!["laptop-peer".to_owned()]);

        // Round 2: sync delivers Forget op and PeerAck advances server & client to 2/2!
        let (ws_stream_2, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/mesh/memory"))
            .await
            .unwrap();
        let outcome_2 = super::super::links::run_client_sync_round_trusted(
            ws_stream_2,
            &cli,
            &cli_access,
            "home-node",
            "home-mac",
            "Home Mac",
        )
        .await;
        assert_eq!(outcome_2, super::super::links::PeerSyncOutcome::Synced);

        // The client's round returns once it has sent the final Ack; the server records it a moment
        // later. Wait (bounded) for that instead of a fixed tick, which lost the race under load.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline
            && srv
                .tombstone_purge_progress()
                .iter()
                .any(|p| p.tombstone_id == forget_res.tombstone_id && p.acked_devices.len() < 2)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        server_task.abort();

        assert!(
            cli.read_file("projects/alpha.md".to_owned(), false)
                .await
                .is_err(),
            "client must have purged forgotten file"
        );

        let srv_progress = srv.tombstone_purge_progress();
        let srv_entry = srv_progress
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("server tracks tombstone");
        assert_eq!(srv_entry.total_devices, 2);
        assert_eq!(srv_entry.acked_devices.len(), 2);
        assert!(srv_entry.pending_devices.is_empty());

        let cli_progress = cli.tombstone_purge_progress();
        let cli_entry = cli_progress
            .iter()
            .find(|p| p.tombstone_id == forget_res.tombstone_id)
            .expect("client tracks remote tombstone");
        assert_eq!(cli_entry.total_devices, 2);
        assert_eq!(cli_entry.acked_devices.len(), 2);
        assert!(cli_entry.pending_devices.is_empty());
    }
}
