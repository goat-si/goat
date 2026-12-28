//! Read-only peer feeds: `/mesh/host_status`, `/mesh/live_heads`, `/mesh/usage` and `/mesh/search`.

use super::*;

pub(super) async fn upgrade_host_status(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(target: "goat2_host_ws::ws::peer",
            node = %peer.node_id,
            "peer host_status refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| host_status_connection(socket, app, peer, machine))
}

/// Resolves only when `node_id` loses [PeerCapability::ReadHostStatus] (or the member watch closes);
/// unrelated mesh membership updates never resolve this future.
pub(super) async fn wait_host_status_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadHostStatus) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

pub(super) async fn host_status_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let payload = build_peer_host_status_with_telemetry(
        app.host.as_ref(),
        machine,
        app.access.reported_drain_state(),
        app.host.relay_telemetry(),
    );
    let Ok(payload_text) = serde_json::to_string(&payload) else {
        let _ = socket.close().await;
        return;
    };
    if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
        tracing::warn!(target: "goat2_host_ws::ws::peer",
            node = %peer.node_id,
            bytes = payload_text.len(),
            "peer host_status payload exceeded host frame cap"
        );
        let _ = socket.close().await;
        return;
    }
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_host_status_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer lost host_status access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct UsageQuery {
    #[serde(default)]
    refresh: Option<bool>,
}

/// `/mesh/live_heads` (Plane ①): `mesh_hello`, then this host's whole live heads digest, then close. Same gate as
/// `/mesh/host_status` (the digest is a projection of what the status counts).
pub(super) async fn upgrade_live_heads(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let (Some(machine), Some(digest)) = (app.host.this_machine(), app.host.live_heads_digest())
    else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| live_heads_connection(socket, app, peer, machine, digest))
}

pub(super) async fn live_heads_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    digest: goat2_mesh::live_heads::LiveHeadDigest,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine,
    };
    let (Ok(hello_text), Ok(payload_text)) = (
        serde_json::to_string(&hello),
        serde_json::to_string(&digest),
    ) else {
        let _ = socket.close().await;
        return;
    };
    if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
        let _ = socket.close().await;
        return;
    }
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_host_status_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer lost host_status access mid-send: closing live heads stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

pub(super) async fn upgrade_usage(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    axum::extract::Query(query): axum::extract::Query<UsageQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadUsage)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(target: "goat2_host_ws::ws::peer",
            node = %peer.node_id,
            "peer usage refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let refresh = query.refresh.unwrap_or(false);
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| usage_connection(socket, app, peer, machine, refresh))
}

pub(super) async fn wait_usage_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::ReadUsage) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

pub(super) async fn resolve_peer_usage_snapshot(
    host: &Arc<dyn WsHost>,
    refresh: bool,
) -> Option<goat2_contracts::UsageLedgerSnapshot> {
    if refresh {
        match tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(true)).await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                // Bounded refresh exceeded budget: fall back to cached snapshot only if the cache
                // has already completed at least one real scan; never report an unscanned empty
                // snapshot as zero usage.
                if host.usage_has_scanned() == Some(false) {
                    None
                } else {
                    host.watch_usage().map(|rx| rx.borrow().clone())
                }
            }
        }
    } else if host.usage_has_scanned() == Some(false) {
        // Truly cold cache (never scanned yet): wait up to PEER_USAGE_REFRESH_TIMEOUT for the
        // first scan to populate real totals. If it still has not finished in time, close the
        // socket without sending zeros so the fleet rollup reports the peer as unreachable rather
        // than quietly counting zero usage. The scan outlives this request: subscribing wakes the
        // ledger's own background loop to scan, and the scan this query starts runs on the
        // blocking pool, so either one finishes, publishes and persists after we give up and the
        // next read answers at once.
        let _ = host.watch_usage();
        tokio::time::timeout(PEER_USAGE_REFRESH_TIMEOUT, host.query_usage(false))
            .await
            .unwrap_or_default()
    } else if let Some(rx) = host.watch_usage() {
        // Warm cache fast path: return cached snapshot immediately without blocking on a full
        // rescan; `watch_usage()` automatically kicks off a non-blocking background refresh
        // whenever the cache is stale.
        Some(rx.borrow().clone())
    } else {
        // Fallback for hosts/mocks that only implement `query_usage`.
        host.query_usage(false).await
    }
}

pub(super) async fn usage_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    refresh: bool,
) {
    let mut members = app.access.subscribe_members();
    let deadline = tokio::time::Instant::now() + PEER_USAGE_SERVER_DEADLINE;
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };
    let send_both = async {
        socket.send(Message::Text(hello_text.into())).await?;
        let Some(snapshot) = resolve_peer_usage_snapshot(&app.host, refresh).await else {
            let _ = socket.close().await;
            return Ok::<(), axum::Error>(());
        };
        let payload = PeerHostUsage {
            machine,
            collected_at: crate::util::now_rfc3339(),
            snapshot,
        };
        let Ok(payload_text) = serde_json::to_string(&payload) else {
            let _ = socket.close().await;
            return Ok(());
        };
        if payload_text.len() > goat2_contracts::limits::HOST_FRAME_MAX_BYTES {
            tracing::warn!(target: "goat2_host_ws::ws::peer",
                node = %peer.node_id,
                bytes = payload_text.len(),
                "peer usage payload exceeded host frame cap"
            );
            let _ = socket.close().await;
            return Ok(());
        }
        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok::<(), axum::Error>(())
    };
    tokio::select! {
        _ = tokio::time::timeout_at(deadline, send_both) => {}
        () = wait_usage_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer lost usage access mid-send: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

/// Maximum time a `/mesh/search` peer stream may remain open waiting for one request/reply cycle.
pub(super) const PEER_SEARCH_SERVER_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(10);

pub(super) async fn upgrade_search(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(target: "goat2_host_ws::ws::peer",
            node = %peer.node_id,
            "peer search refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(index) = app.host.search_index() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| search_connection(socket, app, peer, machine, index))
}

pub(super) async fn wait_search_revoked(
    access: &PeerAccess,
    node_id: &str,
    members: &mut watch::Receiver<BTreeSet<String>>,
) {
    loop {
        if !access.peer_may(node_id, PeerCapability::SearchThreads) {
            return;
        }
        if members.changed().await.is_err() {
            return;
        }
    }
}

pub(super) async fn search_connection(
    mut socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    index: Arc<crate::search::SearchIndex>,
) {
    use crate::search::federated::{PeerSearchRequest, PeerSearchResponse};

    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::SearchThreads)
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        return;
    }

    let deadline = tokio::time::Instant::now() + PEER_SEARCH_SERVER_TIMEOUT;
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = socket.close().await;
        return;
    };

    let exchange = async {
        socket.send(Message::Text(hello_text.into())).await?;

        let req_text = loop {
            match socket.recv().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(payload))) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => return Ok::<(), axum::Error>(()),
                Some(Ok(_)) => continue,
                Some(Err(err)) => return Err(err),
            }
        };

        let response = match serde_json::from_str::<PeerSearchRequest>(&req_text) {
            Ok(wire_req) => {
                let for_person = wire_req.for_person;
                match wire_req.into_local_request() {
                    Ok(local_req) => {
                        // Anti-loop invariant: peer search ALWAYS queries the local index only,
                        // never fanning out to other peers, and is bounded by the shared search
                        // concurrency gate (`SEARCHES_IN_FLIGHT`) so peers cannot flood blocking threads.
                        match app.search_gate.admit() {
                            Some(admitted) => match admitted.slot().await {
                                Some(_permit) => match resolve_peer_scope(&app, local_req).await {
                                    Err(reason) => {
                                        PeerSearchResponse::err(Some(machine.clone()), reason)
                                    }
                                    Ok((local_req, subtree_cut)) => {
                                        match crate::search::run_search(index, local_req).await {
                                            // A subtree cut at its thread cap may miss older matches.
                                            Ok(mut results) => {
                                                results.truncated |= subtree_cut;
                                                if !for_person {
                                                    leave_out_workspace_chats(&app, &mut results);
                                                }
                                                PeerSearchResponse::ok(machine.clone(), results)
                                            }
                                            Err(err) => {
                                                tracing::warn!(target: "goat2_host_ws::ws::peer",
                                                    node = %peer.node_id,
                                                    %err,
                                                    "peer local search failed"
                                                );
                                                PeerSearchResponse::err(
                                                    Some(machine.clone()),
                                                    "local thread search failed",
                                                )
                                            }
                                        }
                                    }
                                },
                                None => PeerSearchResponse::err(
                                    Some(machine.clone()),
                                    "peer search unavailable",
                                ),
                            },
                            None => PeerSearchResponse::err(
                                Some(machine.clone()),
                                "too many peer searches in flight; try again",
                            ),
                        }
                    }
                    Err(reason) => PeerSearchResponse::err(Some(machine.clone()), reason),
                }
            }
            Err(_) => PeerSearchResponse::err(Some(machine.clone()), "invalid search request"),
        };

        let payload_text = match serde_json::to_string(&response) {
            Ok(text) if text.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => text,
            Ok(_) => {
                tracing::warn!(target: "goat2_host_ws::ws::peer",
                    node = %peer.node_id,
                    "peer search payload exceeded host frame cap"
                );
                serde_json::to_string(&PeerSearchResponse::err(
                    Some(machine),
                    "search response exceeded maximum frame size",
                ))
                .unwrap_or_default()
            }
            Err(_) => return Ok(()),
        };

        socket.send(Message::Text(payload_text.into())).await?;
        let _ = socket.close().await;
        Ok(())
    };

    tokio::select! {
        _ = tokio::time::timeout_at(deadline, exchange) => {}
        () = wait_search_revoked(&app.access, &peer.node_id, &mut members) => {
            tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer lost search_threads access mid-query: closing stream");
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.close()).await;
        }
    }
}

/// A `thread` / `subtree` root names a thread of this machine: walk this machine's cards for it (an
/// unknown root is refused). Called with a search gate slot held, and only for a request that has a
/// root, so a plain search reads no cards and a flood of scoped ones stays within the gate. The walk
/// runs off the async executor. Ok carries whether the subtree was cut at its thread cap.
async fn resolve_peer_scope(
    app: &PeerApp,
    mut req: crate::search::SearchRequest,
) -> Result<(crate::search::SearchRequest, bool), &'static str> {
    if req.scope_root.is_none() {
        return Ok((req, false));
    }
    let store = app.host.store();
    tokio::task::spawn_blocking(move || {
        crate::search::scope::resolve_scope_root(&mut req, &store.cards()).map(|cut| (req, cut))
    })
    .await
    .unwrap_or(Err("peer search unavailable"))
}

/// The other machine cannot say which model reads the answer, so an agent there gets no title or
/// text of a chat whose Google Workspace data stays here.
fn leave_out_workspace_chats(app: &PeerApp, results: &mut crate::search::SearchResults) {
    let found = results.matches.len();
    goat2_thread_store::off_async_workers(|| {
        results
            .matches
            .retain(|hit| !app.host.keeps_chat_text_here(&hit.thread_id));
    });
    results.total = (results.total).saturating_sub(found - results.matches.len());
}
