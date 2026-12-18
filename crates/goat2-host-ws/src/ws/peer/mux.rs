//! `/mesh/mux`.

use super::*;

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
                                    error: Some("Invalid peer mux request".to_owned()),
                                    ..Default::default()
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
                                error: Some("Too many in-flight peer mux requests on this stream".to_owned()),
                                ..Default::default()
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
                                PeerMuxOp::HostStatus => {
                                    let status = build_peer_host_status_with_telemetry(
                                        host.as_ref(),
                                        machine,
                                        access.reported_drain_state(),
                                        host.relay_telemetry(),
                                    );
                                    // The asker already holds this status's slow-changing part:
                                    // send only the rest.
                                    let hash = peer_status_hash(&status);
                                    let unchanged = req.if_status_hash.as_deref() == Some(hash.as_str());
                                    PeerMuxResponse {
                                        req_id: req.req_id,
                                        ok: true,
                                        status: Some(if unchanged { status.without_stable_part() } else { status }),
                                        status_hash: Some(hash),
                                        status_unchanged: unchanged,
                                        ..Default::default()
                                    }
                                }
                                PeerMuxOp::Ping => PeerMuxResponse {
                                    req_id: req.req_id,
                                    ok: true,
                                    ..Default::default()
                                },
                                PeerMuxOp::LiveHeads => {
                                    // What changed since the version the asker holds, when this
                                    // host still keeps every delta; else the whole digest.
                                    let deltas = req
                                        .live_heads_since
                                        .and_then(|since| host.live_heads_deltas_since(since.store_epoch, since.digest_seq))
                                        .filter(|deltas| !deltas.is_empty());
                                    if let Some(deltas) = deltas {
                                        PeerMuxResponse {
                                            req_id: req.req_id,
                                            ok: true,
                                            live_head_deltas: deltas,
                                            ..Default::default()
                                        }
                                    } else if let Some(digest) = host.live_heads_digest() {
                                        PeerMuxResponse {
                                            req_id: req.req_id,
                                            ok: true,
                                            live_heads: Some(digest),
                                            ..Default::default()
                                        }
                                    } else {
                                        PeerMuxResponse {
                                            req_id: req.req_id,
                                            ok: false,
                                            error: Some("Live heads are not known on this host yet".to_owned()),
                                            ..Default::default()
                                        }
                                    }
                                }
                            };
                            let encoded = match serde_json::to_string(&resp) {
                                Ok(s) if s.len() <= goat2_contracts::limits::HOST_FRAME_MAX_BYTES => s,
                                Ok(_) => serde_json::to_string(&PeerMuxResponse {
                                    req_id: resp.req_id,
                                    ok: false,
                                    error: Some("Peer mux response exceeded maximum frame size".to_owned()),
                                    ..Default::default()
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
