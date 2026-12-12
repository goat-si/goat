use super::*;

#[test]
fn peer_terminal_input_gate_stops_on_overflow_and_resumes_only_after_drain() {
    let (tx, mut rx) = mpsc::channel::<PeerTerminalInput>(2);
    let mut gate = PeerTerminalInputGate::new(tx);

    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"part1".to_vec(),
        }),
        PeerEnqueueOutcome::Enqueued
    );
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"part2".to_vec(),
        }),
        PeerEnqueueOutcome::Enqueued
    );
    // 3rd frame overflows: latches stopped state and triggers one INPUT_OVERFLOW notice.
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"part3".to_vec(),
        }),
        PeerEnqueueOutcome::Overflowed
    );

    // Even if one slot frees up, trailing newline MUST remain suppressed (never partial paste!).
    let _ = rx.try_recv().unwrap();
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"\n".to_vec(),
        }),
        PeerEnqueueOutcome::Suppressed
    );

    // Resubscribe before full drain marks resume pending; still suppressed until fully drained.
    gate.resume_input("t1");
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"still-blocked".to_vec(),
        }),
        PeerEnqueueOutcome::Suppressed
    );

    // Once completely drained, the next input after resume_input succeeds.
    let _ = rx.try_recv().unwrap();
    assert!(gate.drained());
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"fresh-cmd\n".to_vec(),
        }),
        PeerEnqueueOutcome::Enqueued
    );
}

#[test]
fn peer_terminal_input_gate_does_not_latch_stopped_or_block_resize_on_overflow() {
    let (tx, mut rx) = mpsc::channel::<PeerTerminalInput>(1);
    let mut gate = PeerTerminalInputGate::new(tx);

    // Fill queue with a write, then enqueue a resize: resize must NOT latch stopped.
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"a".to_vec(),
        }),
        PeerEnqueueOutcome::Enqueued
    );
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Resize {
            terminal_id: "t1".into(),
            cols: 120,
            rows: 40,
        }),
        PeerEnqueueOutcome::Suppressed
    );
    let _ = rx.try_recv().unwrap();
    // Because resize did not latch stopped, writes still succeed immediately.
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"b".to_vec(),
        }),
        PeerEnqueueOutcome::Enqueued
    );
    // Overflow with a write to latch stopped, free one slot, and verify resize still passes through.
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Write {
            terminal_id: "t1".into(),
            data: b"c".to_vec(),
        }),
        PeerEnqueueOutcome::Overflowed
    );
    let _ = rx.try_recv().unwrap();
    assert_eq!(
        gate.enqueue(PeerTerminalInput::Resize {
            terminal_id: "t1".into(),
            cols: 100,
            rows: 30,
        }),
        PeerEnqueueOutcome::Enqueued
    );
}
#[test]
fn bad_peer_rpc_diagnostic_identifies_frame_and_never_leaks_secrets() {
    use goat2_host_peer::rpc::PeerRpcRequest;
    let bad_send = serde_json::json!({
        "reqId": "req-1",
        "body": {
            "op": "ui_thread_control",
            "frame": {
                "type": "send_input",
                "reqId": "r",
                "clientRequestId": "c",
                "threadId": "t",
                "text": "hi",
                "mode": "followup",
                "bogusField": true
            }
        }
    })
    .to_string();
    let err = serde_json::from_str::<PeerRpcRequest>(&bad_send).unwrap_err();
    let diag = inspect_bad_peer_rpc_frame(&bad_send, Some(&err));
    assert_eq!(diag.req_id.as_deref(), Some("req-1"));
    assert_eq!(diag.op, Some("ui_thread_control"));
    assert_eq!(diag.frame_type.as_deref(), Some("send_input"));
    assert_eq!(diag.reason, "unknown UI command field");

    // Provider-step, panel, and project custom deserializer errors preserve exact labels.
    let bad_provider = serde_json::json!({
        "reqId": "req-pf",
        "body": {
            "op": "ui_provider_flow",
            "frame": {
                "type": "provider_auth_start",
                "reqId": "r",
                "clientRequestId": "c",
                "instanceId": "codex",
                "machine": { "nodeId": "n", "name": "N" }
            }
        }
    })
    .to_string();
    let err = serde_json::from_str::<PeerRpcRequest>(&bad_provider).unwrap_err();
    let diag = inspect_bad_peer_rpc_frame(&bad_provider, Some(&err));
    assert_eq!(diag.op, Some("ui_provider_flow"));
    assert_eq!(diag.frame_type.as_deref(), Some("provider_auth_start"));
    assert_eq!(
        diag.reason,
        "peer provider step frame must not carry machine"
    );

    // Invalid reqId reports invalid_req_id without echoing invalid id text.
    let blank_req = serde_json::json!({
        "reqId": "   ",
        "body": { "op": "ui_new_thread_options" }
    })
    .to_string();
    let diag = inspect_bad_peer_rpc_frame(&blank_req, None);
    assert_eq!(diag.req_id, None);
    assert_eq!(diag.op, Some("ui_new_thread_options"));
    assert_eq!(diag.reason, "invalid_req_id");

    // Secrets (including lowercase snake_case secrets in body.op) must never appear in diagnostics.
    let canary = "CANARY-SECRET-VALUE";
    let lower_canary = "canary_secret_value";
    for raw in [
        format!(r#"{{"reqId":"r-mal","body":"{canary}"#),
        serde_json::json!({
            "reqId": "r-sec-1",
            "body": {
                "op": "ui_thread_control",
                "frame": {
                    "type": "answer_secret_request",
                    "reqId": "r",
                    "clientRequestId": "c",
                    "threadId": "t",
                    "requestId": "q",
                    "answer": canary
                }
            }
        })
        .to_string(),
        serde_json::json!({
            "reqId": "r-sec-2",
            "body": {
                "op": "ui_thread_control",
                "frame": {
                    "type": "answer_secret_request",
                    "reqId": "r",
                    "clientRequestId": "c",
                    "threadId": "t",
                    "requestId": "q",
                    "answer": { "type": "save", "secret": [canary] }
                }
            }
        })
        .to_string(),
        serde_json::json!({
            "reqId": "r-sec-3",
            "body": {
                "op": canary,
                "frame": { "type": canary }
            }
        })
        .to_string(),
        serde_json::json!({
            "reqId": "r-sec-lower-op",
            "body": {
                "op": lower_canary,
                "frame": { "type": lower_canary }
            }
        })
        .to_string(),
        serde_json::json!({
            "reqId": "r-sec-4",
            canary: true,
            "body": { "op": "ui_new_thread_options" }
        })
        .to_string(),
    ] {
        let err = serde_json::from_str::<PeerRpcRequest>(&raw).unwrap_err();
        let diag = inspect_bad_peer_rpc_frame(&raw, Some(&err));
        let formatted = format!("{diag:?}");
        assert!(
            !formatted.contains("CANARY") && !formatted.contains("canary_secret"),
            "diagnostic leaked secret canary for {raw}: {formatted}"
        );
    }
}

#[tokio::test]
async fn rpc_connection_advertises_bot_model_policy_via_hello_for_host_and_accepts_send_input() {
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::time::Duration;

    use goat2_contracts::{MachineRef, ThreadId, TurnItem};
    use goat2_host_peer::rpc::{PeerRpcRequest, PeerRpcResponse};
    use goat2_host_store::LaneAStore;
    use serde_json::{Value, json};
    use tokio::sync::broadcast;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;

    use crate::api::{
        BotProfile, CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive, WsHost,
        command_error,
    };

    struct PolicyPeerHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: broadcast::Sender<CardUpdate>,
        thread_tx: broadcast::Sender<ThreadLive>,
        policy_on: bool,
        dispatched: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl WsHost for PolicyPeerHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "t".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(&self, _id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _id: &ThreadId) -> Vec<Arc<TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            Err(command_error(Reason::NotAvailable, "unused"))
        }
        fn this_machine(&self) -> Option<MachineRef> {
            Some(MachineRef {
                node_id: "self-host".into(),
                name: "Self Host".into(),
            })
        }
        fn bot_model_policy(&self) -> bool {
            self.policy_on
        }
        async fn handle_peer_rpc_with_access(
            &self,
            _peer: &Peer,
            request: PeerRpcRequest,
            _access: &Arc<PeerAccess>,
        ) -> PeerRpcResponse {
            self.dispatched.lock().unwrap().push(request.req_id.clone());
            PeerRpcResponse::ok(request.req_id, json!({ "ok": true }))
        }
    }

    for policy_on in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let host: Arc<dyn WsHost> = Arc::new(PolicyPeerHost {
            store: Arc::new(store),
            cards_tx: broadcast::channel(8).0,
            thread_tx: broadcast::channel(8).0,
            policy_on,
            dispatched: dispatched.clone(),
        });
        let access = PeerAccess::new("self-host");
        access.set_members(BTreeSet::from([
            "self-host".to_owned(),
            "peer-a".to_owned(),
        ]));
        access.set_member_role("peer-a", PeerRole::Peer);

        let (tx, rx) = mpsc::channel(4);
        let server_task = tokio::spawn(serve_peers(
            rx,
            peer_router(host, access, WsOptions::default()),
        ));

        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((
            peer_io(Vec::new(), server),
            Peer {
                node_id: "peer-a".into(),
                name: "Travel Mac".into(),
            },
        ))
        .await
        .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://peer{PEER_RPC_PATH}"), client)
                .await
                .expect("rpc upgrade");
        let hello_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let ClientMessage::Text(hello_text) = hello_msg else {
            panic!("expected text hello");
        };
        let hello: Value = serde_json::from_str(&hello_text).unwrap();
        assert_eq!(hello["type"], "mesh_hello");
        let caps = hello["hello"]["capabilities"].as_array().unwrap();
        let has_policy = caps
            .iter()
            .any(|c| c.as_str() == Some(goat2_contracts::BOT_MODEL_POLICY_CAPABILITY));
        assert_eq!(
            has_policy, policy_on,
            "rpc_connection mesh_hello BOT_MODEL_POLICY_CAPABILITY mismatch for policy_on={policy_on}: {hello}"
        );

        // Send a real `send_input` with `contextRecords` and `modelOverride` over `/mesh/rpc`.
        let req = json!({
            "reqId": "rpc-4450-ws",
            "body": {
                "op": "ui_thread_control",
                "frame": {
                    "type": "send_input",
                    "reqId": "r-1",
                    "clientRequestId": "c-1",
                    "threadId": "thr_1",
                    "text": "hello",
                    "mode": "followup",
                    "contextRecords": [
                        { "kind": "thread", "mentionId": "m_1", "threadId": "thr_2" }
                    ],
                    "modelOverride": {
                        "selection": { "instanceId": "codex", "model": "gpt-6.1-terra" }
                    }
                }
            }
        });
        ws.send(ClientMessage::Text(req.to_string().into()))
            .await
            .unwrap();
        let resp_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let ClientMessage::Text(resp_text) = resp_msg else {
            panic!("expected text rpc response");
        };
        let resp: PeerRpcResponse = serde_json::from_str(&resp_text).unwrap();
        assert!(resp.ok, "send_input over /mesh/rpc failed: {resp:?}");
        assert_eq!(resp.req_id, "rpc-4450-ws");
        assert_eq!(
            dispatched.lock().unwrap().as_slice(),
            &["rpc-4450-ws".to_owned()]
        );

        let _ = ws.close(None).await;
        drop(ws);
        drop(tx);
        let _ = tokio::time::timeout(Duration::from_secs(5), server_task).await;
    }
}
