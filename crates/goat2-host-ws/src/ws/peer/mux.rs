//! `/mesh/remote_update` and `/mesh/mux`.

use super::*;

pub(super) async fn upgrade_remote_update(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    let Some(coordinator) = app.host.remote_update() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(machine) = app.host.this_machine() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| remote_update_connection(socket, app, peer, machine, coordinator))
}

pub(super) async fn remote_update_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
    coordinator: Arc<crate::remote_update::RemoteUpdateCoordinator>,
) {
    use crate::remote_update::RemoteUpdateCaller;
    use crate::remote_update_dispatch::{
        RemoteUpdateRequest, RemoteUpdateResponse, execute_remote_update_request,
    };

    let (mut sink, mut stream) = socket.split();
    // Subscribe before re-checking membership so revocation racing with upgrade cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::RemoteUpdate)
    {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: hello_for_host(app.host.as_ref()),
        machine,
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_RPC_WRITE_TIMEOUT, sink.close()).await;
        return;
    };
    if tokio::time::timeout(
        PEER_RPC_WRITE_TIMEOUT,
        sink.send(Message::Text(hello_text.into())),
    )
    .await
    .is_err()
    {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        return;
    }

    let executor = app.host.remote_update_executor();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );

    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let has_cap = app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate);
                        let is_self = peer.node_id == app.access.self_id();
                        let revoked = !has_cap && !is_self;
                        let caller = RemoteUpdateCaller::mesh_peer(
                            peer.node_id.clone(),
                            has_cap,
                            is_self,
                            false,
                            revoked,
                        );
                        let resp = match serde_json::from_str::<RemoteUpdateRequest>(&text) {
                            Ok(req) => {
                                execute_remote_update_request(
                                    &coordinator,
                                    Arc::clone(&executor),
                                    &caller,
                                    req,
                                )
                                .await
                            }
                            Err(err) => RemoteUpdateResponse::err(
                                extract_peer_req_id(&text),
                                crate::api::ErrorCode::InvalidRequest,
                                "invalid_request",
                                format!("invalid peer remote update request: {err}"),
                            ),
                        };
                        let Ok(encoded) = serde_json::to_string(&resp) else {
                            break;
                        };
                        if tokio::time::timeout(
                            PEER_RPC_WRITE_TIMEOUT,
                            sink.send(Message::Text(encoded.into())),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::RemoteUpdate) {
                    tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer lost remote_update access: closing stream");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && tokio::time::timeout(
                        PEER_RPC_WRITE_TIMEOUT,
                        sink.send(Message::Text(ping.into())),
                    )
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

pub(super) async fn upgrade_mux(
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
            "peer mux refused: this host's machine id is not known yet"
        );
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| mux_connection(socket, app, peer, machine))
}

/// Maximum time a `/mesh/mux` socket write may block before closing the stalled peer stream.
pub(super) const PEER_MUX_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) async fn mux_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    machine: goat2_contracts::MachineRef,
) {
    let (mut sink, mut stream) = socket.split();
    // Subscribe BEFORE checking membership so a revocation between upgrade and hello cannot be missed.
    let mut members = app.access.subscribe_members();
    if !app
        .access
        .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
    {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    }
    let hello = HostFrame::MeshHello {
        hello: this_hello(),
        machine: machine.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, sink.close()).await;
        return;
    };

    let (out_tx, mut out_rx) = mpsc::channel::<String>(MAX_PEER_MUX_IN_FLIGHT * 2 + 2);
    if out_tx.try_send(hello_text).is_err() {
        return;
    }
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            match tokio::time::timeout(
                PEER_MUX_WRITE_TIMEOUT,
                sink.send(Message::Text(text.into())),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
        let _ = writer_done_tx.send(());
    });

    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PEER_MUX_IN_FLIGHT));
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    let mut in_flight = Vec::<tokio::task::AbortHandle>::new();

    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        if matches!(serde_json::from_str::<ClientFrame>(&text), Ok(ClientFrame::Pong { .. })) {
                            continue;
                        }
                        let req = match serde_json::from_str::<PeerMuxRequest>(&text) {
                            Ok(req) if !req.req_id.trim().is_empty() && req.req_id.len() <= 256 => req,
                            _ => {
                                let resp = PeerMuxResponse {
                                    req_id: extract_peer_req_id(&text).unwrap_or_default(),
                                    ok: false,
                                    status: None,
                                    live_heads: None,
                                    error: Some("Invalid peer mux request".to_owned()),
                                };
                                if let Ok(encoded) = serde_json::to_string(&resp)
                                    && out_tx.try_send(encoded).is_err()
                                {
                                    break;
                                }
                                continue;
                            }
                        };
                        // Re-check ReadHostStatus per frame so a request read in the same select!
                        // poll as a revocation or role demotion is never dispatched.
                        if !app
                            .access
                            .peer_may(&peer.node_id, PeerCapability::ReadHostStatus)
                        {
                            tracing::info!(target: "goat2_host_ws::ws::peer",
                                node = %peer.node_id,
                                "peer lost host_status access before mux frame dispatch: closing mux stream"
                            );
                            break;
                        }
                        let Ok(permit) = sem.clone().try_acquire_owned() else {
                            let resp = PeerMuxResponse {
                                req_id: req.req_id,
                                ok: false,
                                status: None,
                                live_heads: None,
                                error: Some("Too many in-flight peer mux requests on this stream".to_owned()),
                            };
                            if let Ok(encoded) = serde_json::to_string(&resp)
                                && out_tx.try_send(encoded).is_err()
                            {
                                break;
                            }
                            continue;
                        };
                        let host = app.host.clone();
                        let access = app.access.clone();
                        let machine = machine.clone();
                        let tx = out_tx.clone();
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp = match req.op {
                                PeerMuxOp::HostStatus => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: Some(build_peer_host_status_with_telemetry(
                                        host.as_ref(),
                                        machine,
                                        access.reported_drain_state(),
                                        None,
                                    )),
                                    live_heads: None,
                                    error: None,
                                },
                                PeerMuxOp::Ping => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    status: None,
                                    live_heads: None,
                                    error: None,
                                },
                                PeerMuxOp::LiveHeads => match host.live_heads_digest() {
                                    Some(digest) => PeerMuxResponse {
                                        req_id: req.req_id,
                                        ok: true,
                                        status: None,
                                        live_heads: Some(digest),
                                        error: None,
                                    },
                                    None => PeerMuxResponse {
                                        req_id: req.req_id,
                                        ok: false,
                                        status: None,
                                        live_heads: None,
                                        error: Some("Live heads are not known on this host yet".to_owned()),
                                    },
                                },
                            };
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerMuxResponse {
                                    req_id: resp.req_id,
                                    ok: false,
                                    status: None,
                                    live_heads: None,
                                    error: Some("Peer mux response exceeded maximum frame size".to_owned()),
                                })
                                .unwrap_or_default(),
                                Err(_) => return,
                            };
                            let _ = tokio::time::timeout(PEER_MUX_WRITE_TIMEOUT, tx.send(encoded)).await;
                        })
                        .abort_handle();
                        in_flight.retain(|h| !h.is_finished());
                        in_flight.push(handle);
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadHostStatus) {
                    tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer left the mesh: its mux stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                if let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() })
                    && out_tx.try_send(ping).is_err()
                {
                    break;
                }
            }
        }
    }
    for h in in_flight {
        h.abort();
    }
    writer.abort();
}
