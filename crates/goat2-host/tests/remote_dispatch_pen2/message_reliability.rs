use super::*;

fn send(s: &Setup, key: &str, mode: InputMode) -> ThreadSendArgs {
    ThreadSendArgs {
        thread_id: s.lane_id.clone(),
        host: s.remote.then(|| "peer-b".to_owned()),
        text: format!("instruction {key}"),
        mode: Some(mode),
        client_request_id: Some(key.to_owned()),
        wait_for_reply: None,
        wait_timeout_ms: None,
        reply_to: None,
        attachments: None,
        purpose: None,
        subject: None,
    }
}

#[tokio::test]
async fn unknown_peer_mode_cannot_replay_an_accepted_key_or_fence_the_target() {
    let s = Setup::new(true, "mode-replay").await;
    let mcp = s.peer_a.host.mcp();
    let first = send(&s, "first", InputMode::Steer);
    unwrap_ok(mcp.thread_send(&s.coord_caller, first).await);
    for key in ["fresh", "first"] {
        let bad = send(&s, key, InputMode::Unknown("queue".into()));
        let error = surface_error(mcp.thread_send(&s.coord_caller, bad).await);
        assert_eq!(error.reason, "invalid_params");
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert!(!error.retryable);
        // Bypass the sender check to simulate a newer peer sending its own open enum.
        let reply = s
            .peer_b
            .host
            .handle_peer_rpc(
                &Peer {
                    node_id: "peer-a".into(),
                    name: "peer-a".into(),
                },
                PeerRpcRequest {
                    brain_fence: None,
                    req_id: format!("raw-{key}"),
                    body: PeerRpcBody::SendThread {
                        caller_thread_id: s.coord_id.clone(),
                        caller_runtime_mode: Some(RuntimeMode::FullAccess),
                        thread_id: s.lane_id.clone(),
                        text: "invalid peer message".into(),
                        mode: Some(InputMode::Unknown("future-mode".into())),
                        client_request_id: Some(key.into()),
                        reply_to: None,
                        inside_origin: false,
                        grant: None,
                        attachments: Vec::new(),
                        exchange: None,
                    },
                },
            )
            .await;
        assert_eq!(reply.error.unwrap().reason, "invalid_params");
    }
    unwrap_ok(
        mcp.thread_send(&s.coord_caller, send(&s, "fresh", InputMode::Followup))
            .await,
    );
    let accepted = s.peer_b.host.store().read_after(&s.lane_id, 0).unwrap().into_iter()
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("instruction fresh")))
        .count();
    assert_eq!(accepted, 1);
    s.shutdown().await;
}

#[tokio::test]
async fn ordered_sends_keep_their_message_ids_across_redial() {
    for remote in [false, true] {
        let s = Setup::new(remote, "ordered").await;
        let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
        if remote {
            dialer.register("worker", "peer-b", s.peer_b.streams.clone());
            s.peer_a.host.set_peer_dialer(dialer.clone());
        }
        let mcp = s.peer_a.host.mcp();
        let mut ids = Vec::new();
        for (key, mode) in [("one", InputMode::Steer), ("two", InputMode::Followup)] {
            let mut args = send(&s, key, mode);
            if remote {
                args.host = Some("worker".into());
            }
            let first = unwrap_ok(mcp.thread_send(&s.coord_caller, args.clone()).await);
            if remote {
                dialer.unregister("worker");
                let offline = surface_error(mcp.thread_send(&s.coord_caller, args.clone()).await);
                assert_eq!(offline.reason, "peer_unreachable");
                assert!(offline.retryable);
                dialer.register("peer-b", "peer-b", s.peer_b.streams.clone());
                args.host = Some("peer-b".into());
                dialer.register("worker", "peer-b", s.peer_b.streams.clone());
            }
            let retry = unwrap_ok(mcp.thread_send(&s.coord_caller, args).await);
            assert_eq!(retry["deduplicated"], true);
            assert_eq!(retry["inputId"], first["inputId"]);
            assert_eq!(first["messageId"], first["inputId"]);
            assert_eq!(retry["messageId"], first["inputId"]);
            ids.push(first["inputId"].as_str().unwrap().to_owned());
        }
        let actual: Vec<_> = s
            .lane_peer()
            .host
            .store()
            .read_after(&s.lane_id, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) if i.text.contains("instruction ") => {
                    Some(i.input_id.as_str().to_owned())
                }
                _ => None,
            })
            .collect();
        assert_eq!(actual, ids);
        s.shutdown().await;
    }
}

#[tokio::test]
async fn suppressed_reports_are_recorded_but_never_claim_delivery_on_retry() {
    for remote in [false, true] {
        let s = Setup::with(remote, "suppressed", |a| OptOut::DELIVERY_NONE.apply(a)).await;
        let args = OriginReportArgs {
            status: OriginReportStatus::Progress,
            summary: "suppressed progress".into(),
            client_request_id: Some("progress-1".into()),
            attachments: None,
        };
        let mcp = s.lane_peer().host.mcp();
        let first = unwrap_ok(mcp.origin_report(&s.lane_caller, args.clone()).await);
        let retry = unwrap_ok(mcp.origin_report(&s.lane_caller, args).await);
        assert_eq!(retry["deduplicated"], true);
        assert_eq!(retry["correlationId"], first["correlationId"]);
        assert_eq!(retry["sequence"], first["sequence"]);
        for result in [first, retry] {
            assert_eq!(result["recorded"], true);
            assert_eq!(result["delivered"], false, "{result}");
        }
        s.shutdown().await;
    }
}

#[tokio::test]
async fn pending_origin_report_survives_worker_restart_and_preserves_correlation() {
    use super::super::delegation_delivery::make_peer_at;
    let s = Setup::new(true, "restart").await;
    let report = OriginReportArgs {
        status: OriginReportStatus::Progress,
        summary: "checkpoint before restart".into(),
        client_request_id: Some("checkpoint".into()),
        attachments: None,
    };
    s.peer_b
        .host
        .set_peer_dialer(LoopbackMeshDialer::new("peer-b", "peer-b"));
    let failed = surface_error(
        s.peer_b
            .host
            .mcp()
            .origin_report(&s.lane_caller, report.clone())
            .await,
    );
    assert_eq!(failed.reason, "peer_unreachable");
    assert!(failed.retryable);
    let next = send(&s, "resume", InputMode::Steer);
    let Setup {
        peer_a,
        peer_b,
        lane_id,
        coord_caller,
        coord_id,
        ..
    } = s;
    peer_b.host.shutdown().await;
    peer_b.server.abort();
    let dir = peer_b._dir;
    drop(peer_b.host);
    let (reopened, settled) = make_peer_at("peer-b", &["peer-a", "peer-b"], dir.path(), 2).await;
    connect(&peer_a, &reopened);
    reopened.host.start(&settled).await.unwrap();
    unwrap_ok(peer_a.host.mcp().thread_send(&coord_caller, next).await);
    let caller = wait_for_active_caller(&reopened.host, &reopened.fake, &lane_id).await;
    let mcp = reopened.host.mcp();
    let mut changed = report.clone();
    changed.summary = "different checkpoint".into();
    assert_eq!(
        surface_error(mcp.origin_report(&caller, changed).await).reason,
        "idempotency_mismatch"
    );
    let delivered = unwrap_ok(mcp.origin_report(&caller, report.clone()).await);
    let replay = unwrap_ok(mcp.origin_report(&caller, report).await);
    assert_eq!(delivered["sequence"], 1);
    assert_eq!(delivered["delivered"], true);
    assert_eq!(replay["deduplicated"], true);
    assert_eq!(replay["sequence"], delivered["sequence"]);
    assert_eq!(replay["correlationId"], delivered["correlationId"]);
    let correlation = delivered["correlationId"].as_str().unwrap();
    let log = peer_a.host.store().read_after(&coord_id, 0).unwrap();
    assert_eq!(log.iter().filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains("checkpoint before restart") && i.client_request_id.contains(correlation))).count(), 1);
    reopened.host.shutdown().await;
    peer_a.host.shutdown().await;
}

#[tokio::test]
async fn a_remote_wait_replays_the_terminal_event_after_reconnect() {
    let s = Setup::new(true, "wait-reconnect").await;
    let args = goat2_host::api::ThreadWaitArgs {
        thread_id: s.lane_id.clone(),
        host: Some("peer-b".into()),
        run_id: Some(s.lane_caller.run_id.clone()),
        timeout_ms: Some(30000),
        after_seq: None,
        input_id: None,
        return_reply: None,
        until_delegated_work_settled: None,
    };
    let mcp = s.peer_a.host.mcp();
    let wait = mcp.thread_wait(&s.coord_caller, args.clone());
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert!(s.peer_b.fake.finish_turn(&s.lane_id, "terminal progress"));
    let finished = unwrap_ok(wait.await);
    assert_eq!(finished["released"], "completed");
    connect(&s.peer_a, &s.peer_b);
    let replay = unwrap_ok(mcp.thread_wait(&s.coord_caller, args).await);
    assert_eq!(replay["runId"], s.lane_caller.run_id.as_str());
    assert_eq!(replay["outcome"], "completed");
    s.peer_a.host.shutdown().await;
    s.peer_b.host.shutdown().await;
}

/// A mixed-version peer returning a legacy receipt, an empty success, or dropping the reply.
struct ReceiptPeer(Option<serde_json::Value>, Option<Host>);

#[async_trait]
impl PeerDialer for ReceiptPeer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt, StreamExt};
        use goat2_contracts::{HostFrame, MeshHello};
        use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_SEND_MODE};
        use tokio_tungstenite::tungstenite::Message;
        let (client, server) = tokio::io::duplex(1 << 16);
        let value = self.0.clone();
        let origin = self.1.clone();
        let node = host.to_owned();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        MESH_CAP_REMOTE_DISPATCH.into(),
                        MESH_CAP_REMOTE_SEND_MODE.into(),
                    ],
                    host_version: "test".into(),
                },
                machine: serde_json::from_value(serde_json::json!({"nodeId":node,"name":node}))
                    .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let frame = ws.next().await.unwrap().unwrap();
            let request: PeerRpcRequest = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert!(matches!(
                request.body,
                PeerRpcBody::SendThread { .. } | PeerRpcBody::DeliverOriginReport { .. }
            ));
            if let Some(origin) = origin {
                let response = origin
                    .handle_peer_rpc(
                        &Peer {
                            node_id: "peer-b".into(),
                            name: "peer-b".into(),
                        },
                        request,
                    )
                    .await;
                assert!(response.ok);
            } else if let Some(value) = value {
                let reply = serde_json::json!({"reqId":request.req_id,"ok":true,"value":value});
                ws.send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
            ws.close(None).await.unwrap();
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.into(),
            peer_name: host.into(),
            expect_device: Some(host.into()),
        })
    }
}

#[tokio::test]
async fn an_incomplete_or_lost_send_receipt_is_not_a_success_or_a_safe_retry() {
    let s = Setup::new(true, "receipts").await;
    let mcp = s.peer_a.host.mcp();
    let legacy = serde_json::json!({"threadId":s.lane_id,"inputId":"old-input"});
    s.peer_a
        .host
        .set_peer_dialer(Arc::new(ReceiptPeer(Some(legacy), None)));
    let first = unwrap_ok(
        mcp.thread_send(&s.coord_caller, send(&s, "old", InputMode::Steer))
            .await,
    );
    assert_eq!(first["messageId"], "old-input");
    for (key, value) in [("empty", Some(serde_json::json!({}))), ("lost", None)] {
        s.peer_a
            .host
            .set_peer_dialer(Arc::new(ReceiptPeer(value, None)));
        let failure = surface_error(
            mcp.thread_send(&s.coord_caller, send(&s, key, InputMode::Steer))
                .await,
        );
        assert_eq!(failure.code, ErrorCode::UnknownOutcome);
        assert!(!failure.retryable);
    }
    s.shutdown().await;
}

#[tokio::test]
async fn an_unconfirmed_report_does_not_complete_the_receipt() {
    let s = Setup::new(true, "wrong-origin").await;
    let args = OriginReportArgs {
        status: OriginReportStatus::Progress,
        summary: "confirm receipt".into(),
        client_request_id: Some("only-once".into()),
        attachments: None,
    };
    let bad = serde_json::json!({"originThreadId":"different","delivered":true});
    s.peer_b
        .host
        .set_peer_dialer(Arc::new(ReceiptPeer(Some(bad), None)));
    let mcp = s.peer_b.host.mcp();
    let error = surface_error(mcp.origin_report(&s.lane_caller, args.clone()).await);
    assert_eq!(error.code, ErrorCode::UnknownOutcome);
    connect(&s.peer_a, &s.peer_b);
    let result = unwrap_ok(mcp.origin_report(&s.lane_caller, args).await);
    assert_eq!(result["sequence"], 1);
    assert_eq!(result["delivered"], true);
    assert!(result.get("deduplicated").is_none());
    s.shutdown().await;
}

#[tokio::test]
async fn report_committed_before_disconnect_is_safe_to_retry_only_with_its_key() {
    let s = Setup::new(true, "lost-report").await;
    for keyed in [true, false] {
        let summary = format!("committed before disconnect keyed={keyed}");
        let args = OriginReportArgs {
            status: OriginReportStatus::Progress,
            summary: summary.clone(),
            client_request_id: keyed.then(|| "lost-progress".to_owned()),
            attachments: None,
        };
        s.peer_b
            .host
            .set_peer_dialer(Arc::new(ReceiptPeer(None, Some(s.peer_a.host.clone()))));
        let mcp = s.peer_b.host.mcp();
        let failure = surface_error(mcp.origin_report(&s.lane_caller, args.clone()).await);
        connect(&s.peer_a, &s.peer_b);
        if keyed {
            assert!(failure.retryable);
            let result = unwrap_ok(mcp.origin_report(&s.lane_caller, args).await);
            assert_eq!(result["sequence"], 1);
        }
        let log = s.peer_a.host.store().read_after(&s.coord_id, 0).unwrap();
        assert_eq!(
            log.iter()
                .filter(
                    |l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text.contains(&summary))
                )
                .count(),
            1
        );
        if !keyed {
            assert_eq!(failure.code, ErrorCode::UnknownOutcome);
            assert!(!failure.retryable);
        }
    }
    s.shutdown().await;
}
