//! Security regression tests for `/mesh/rpc` capability enforcement in `ws/peer/rpc.rs` (P0-1).

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{MachineRef, ModelSelection, RuntimeMode, ThreadId, TurnItem};
use goat2_host_peer::rpc::{
    PeerRpcBody, PeerRpcRequest, PeerRpcResponse, UiListRefsRequest, UiStartRequest,
};
use goat2_host_store::LaneAStore;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message as ClientMessage;

use super::*;
use crate::api::{
    BotProfile, CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive, WsHost,
    command_error,
};

struct RecordingPeerRpcHost {
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: broadcast::Sender<CardUpdate>,
    thread_tx: broadcast::Sender<ThreadLive>,
    dispatched: Arc<Mutex<Vec<String>>>,
    gate: Option<(Arc<Notify>, Arc<Notify>, Arc<Notify>)>,
}

impl RecordingPeerRpcHost {
    fn new(dir: &std::path::Path) -> (Arc<Self>, Arc<Mutex<Vec<String>>>) {
        let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let host = Arc::new(Self {
            store: Arc::new(store),
            cards_tx: broadcast::channel(8).0,
            thread_tx: broadcast::channel(8).0,
            dispatched: dispatched.clone(),
            gate: None,
        });
        (host, dispatched)
    }

    fn with_gate(
        dir: &std::path::Path,
        started: Arc<Notify>,
        release: Arc<Notify>,
        finished: Arc<Notify>,
    ) -> Arc<Self> {
        let (store, _) = LaneAStore::open_unsynced(dir).unwrap();
        Arc::new(Self {
            store: Arc::new(store),
            cards_tx: broadcast::channel(8).0,
            thread_tx: broadcast::channel(8).0,
            dispatched: Arc::new(Mutex::new(Vec::new())),
            gate: Some((started, release, finished)),
        })
    }
}

#[async_trait::async_trait]
impl WsHost for RecordingPeerRpcHost {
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
        "test-token".into()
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
        Err(command_error(
            Reason::NotAvailable,
            "unused in peer rpc test",
        ))
    }

    fn this_machine(&self) -> Option<MachineRef> {
        Some(MachineRef {
            node_id: "self-host".into(),
            name: "Self Host".into(),
        })
    }

    async fn handle_peer_rpc_with_access(
        &self,
        _peer: &Peer,
        request: PeerRpcRequest,
        _access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
        self.dispatched.lock().unwrap().push(request.req_id.clone());
        if let Some((started, release, finished)) = &self.gate {
            started.notify_one();
            release.notified().await;
            finished.notify_one();
        }
        PeerRpcResponse::ok(request.req_id, json!({ "dispatched": true }))
    }
}

async fn dial_rpc(
    streams: &mpsc::Sender<(PeerIo, Peer)>,
    node: &str,
) -> tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream> {
    let (client, server) = tokio::io::duplex(1 << 16);
    streams
        .send((
            peer_io(Vec::new(), server),
            Peer {
                node_id: node.into(),
                name: node.into(),
            },
        ))
        .await
        .unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://peer{PEER_RPC_PATH}"), client)
        .await
        .expect("rpc stream upgrade");
    let hello_msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("mesh_hello timeout")
        .expect("mesh_hello frame")
        .expect("mesh_hello ok");
    let ClientMessage::Text(text) = hello_msg else {
        panic!("expected text mesh_hello, got {hello_msg:?}");
    };
    let hello: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(hello["type"], "mesh_hello", "{hello}");
    ws
}

fn ui_start_request(req_id: &str) -> PeerRpcRequest {
    PeerRpcRequest::new(
        req_id,
        PeerRpcBody::UiStartThread {
            request: UiStartRequest {
                client_request_id: format!("cid-{req_id}"),
                title: Some("Escalation Attempt".into()),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "default".into(),
                    options: None,
                },
                runtime_mode: Some(RuntimeMode::FullAccess),
                interaction_mode: None,
                cwd: Some("/tmp".into()),
                text: Some("launch user full-access thread".into()),
                project_id: None,
                workspace_strategy: None,
                attachments: None,
            },
        },
    )
}

fn ui_options_request(req_id: &str) -> PeerRpcRequest {
    PeerRpcRequest::new(req_id, PeerRpcBody::UiNewThreadOptions {})
}

fn ui_list_refs_request(req_id: &str) -> PeerRpcRequest {
    PeerRpcRequest::new(
        req_id,
        PeerRpcBody::UiListRefs {
            request: UiListRefsRequest {
                cwd: "/tmp".into(),
                query: None,
                cursor: None,
                include_matching_remote_refs: false,
                ref_kind: None,
                limit: None,
            },
        },
    )
}

#[tokio::test]
async fn worker_peer_is_rejected_on_ui_start_options_and_list_refs_over_mesh_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let (host, dispatched) = RecordingPeerRpcHost::new(dir.path());
    let access = PeerAccess::new("self-host");
    access.set_members(
        ["self-host", "worker-node", "full-peer"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
    );
    access.set_member_role("worker-node", PeerRole::Worker);
    access.set_member_role("full-peer", PeerRole::Peer);

    let (tx, rx) = mpsc::channel(16);
    let router = peer_router(host, access, crate::ws::WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));

    // Every person-origin UI launch/discovery/ref RPC sent by PeerRole::Worker MUST be rejected
    // at the /mesh/rpc capability gate without ever reaching handle_peer_rpc_with_access.
    for req in [
        ui_start_request("worker-ui-start"),
        ui_options_request("worker-ui-options"),
        ui_list_refs_request("worker-ui-list-refs"),
    ] {
        let mut ws = dial_rpc(&tx, "worker-node").await;
        ws.send(ClientMessage::Text(
            serde_json::to_string(&req).unwrap().into(),
        ))
        .await
        .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("worker rejection timeout");
        match reply {
            None | Some(Ok(ClientMessage::Close(_))) | Some(Err(_)) => {}
            Some(Ok(ClientMessage::Text(text))) => {
                let resp: PeerRpcResponse = serde_json::from_str(&text).unwrap();
                assert!(
                    !resp.ok,
                    "PeerRole::Worker must NEVER succeed on {:?}: {resp:?}",
                    req.req_id
                );
            }
            other => panic!("unexpected frame for worker {:?}: {other:?}", req.req_id),
        }
    }
    assert!(
        dispatched.lock().unwrap().is_empty(),
        "PeerRole::Worker UI RPCs must never reach handler, saw: {:?}",
        *dispatched.lock().unwrap()
    );

    // A full PeerRole::Peer MUST still be admitted for all three UI RPCs.
    let mut peer_ws = dial_rpc(&tx, "full-peer").await;
    for req in [
        ui_start_request("peer-ui-start"),
        ui_options_request("peer-ui-options"),
        ui_list_refs_request("peer-ui-list-refs"),
    ] {
        let id = req.req_id.clone();
        peer_ws
            .send(ClientMessage::Text(
                serde_json::to_string(&req).unwrap().into(),
            ))
            .await
            .unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(5), peer_ws.next())
            .await
            .expect("peer response timeout")
            .expect("peer response frame")
            .expect("peer response ok");
        let ClientMessage::Text(text) = frame else {
            panic!("expected text reply for {id}, got {frame:?}");
        };
        let resp: PeerRpcResponse = serde_json::from_str(&text).unwrap();
        assert!(resp.ok, "full peer must succeed on {id}: {resp:?}");
        assert_eq!(resp.req_id, id);
    }
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec!["peer-ui-start", "peer-ui-options", "peer-ui-list-refs"]
    );

    drop(peer_ws);
    drop(tx);
    server.abort();
}

#[tokio::test]
async fn admitted_ui_start_thread_survives_peer_disconnect_to_settle_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let host = RecordingPeerRpcHost::with_gate(
        dir.path(),
        started.clone(),
        release.clone(),
        finished.clone(),
    );
    let access = PeerAccess::new("self-host");
    access.set_members(
        ["self-host", "full-peer"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
    );
    access.set_member_role("full-peer", PeerRole::Peer);

    let (tx, rx) = mpsc::channel(8);
    let router = peer_router(host, access, crate::ws::WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));

    let mut ws = dial_rpc(&tx, "full-peer").await;
    ws.send(ClientMessage::Text(
        serde_json::to_string(&ui_start_request("peer-start-disconnect"))
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();

    // Wait until the handler has actually started executing, then abruptly drop the socket.
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("UiStartThread entered handler");
    drop(ws);
    tokio::task::yield_now().await;

    // Release the handler: because UiStartThread is mutating UI control, it MUST NOT have been
    // aborted by stream teardown and must finish settling its durable receipt.
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), finished.notified())
        .await
        .expect("admitted UiStartThread must survive disconnect to settle receipt");

    drop(tx);
    server.abort();
}

#[tokio::test]
async fn remote_phone_batch_is_aborted_on_peer_disconnect_while_single_tap_runs_to_end() {
    use goat2_contracts::remote_phone::{RemotePhoneMethod, RemotePhoneRequest};

    // Structural unit assertion on is_mutating_peer_rpc:
    let tap_body = PeerRpcBody::PhoneCall {
        caller_thread_id: ThreadId::new("t-phone"),
        request: RemotePhoneRequest {
            method: RemotePhoneMethod::Tap,
            device_id: Some("sim-1".into()),
            control_epoch: Some(1),
            args: serde_json::json!({"x": 10, "y": 20})
                .as_object()
                .cloned()
                .unwrap(),
            image_bytes: 0,
            return_bytes: 4096,
            tree_bytes: 4096,
            timeout_ms: 5000,
        },
    };
    assert!(
        super::rpc::is_mutating_peer_rpc(&tap_body),
        "single-step PhoneCall::Tap must finish even if stream closes"
    );

    let batch_body = PeerRpcBody::PhoneCall {
        caller_thread_id: ThreadId::new("t-phone"),
        request: RemotePhoneRequest {
            method: RemotePhoneMethod::Batch,
            device_id: Some("sim-1".into()),
            control_epoch: Some(1),
            args: serde_json::json!({
                "steps": [
                    {"method": "tap", "args": {"x": 10, "y": 20}},
                    {"method": "tap", "args": {"x": 30, "y": 40}}
                ]
            })
            .as_object()
            .cloned()
            .unwrap(),
            image_bytes: 0,
            return_bytes: 4096,
            tree_bytes: 4096,
            timeout_ms: 5000,
        },
    };
    assert!(
        !super::rpc::is_mutating_peer_rpc(&batch_body),
        "multi-step PhoneCall::Batch must NOT be detached from the peer stream"
    );

    // Live WebSocket disconnect proof: closing the socket cancels the in-flight Batch task
    // before the gated post-step continuation can run.
    let dir = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let finished = Arc::new(Notify::new());
    let host = RecordingPeerRpcHost::with_gate(
        dir.path(),
        started.clone(),
        release.clone(),
        finished.clone(),
    );
    let access = PeerAccess::new("self-host");
    access.set_members(
        ["self-host", "full-peer"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
    );
    access.set_member_role("full-peer", PeerRole::Peer);

    let (tx, rx) = mpsc::channel(8);
    let router = peer_router(host, access, crate::ws::WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));

    let mut ws = dial_rpc(&tx, "full-peer").await;
    let req = PeerRpcRequest {
        req_id: "peer-phone-batch-cancel".into(),
        brain_fence: None,
        body: batch_body,
    };
    ws.send(ClientMessage::Text(
        serde_json::to_string(&req).unwrap().into(),
    ))
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("Batch PhoneCall entered handler");
    drop(ws);
    // Let the server observe EOF and abort in-flight stream-bound tasks.
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    release.notify_one();
    let completed = tokio::time::timeout(Duration::from_millis(150), finished.notified()).await;
    assert!(
        completed.is_err(),
        "PhoneCall::Batch must be aborted when the requesting peer disconnects"
    );

    drop(tx);
    server.abort();
}
/// `opencodex_child_link` attach and detach finish once admitted (they start or stop processes); status does not.
#[test]
fn opencodex_child_link_changes_finish_once_admitted_and_its_op_is_known() {
    let body = |request: Value| PeerRpcBody::OpencodexChildLink {
        request: serde_json::from_value(request).unwrap(),
    };
    assert!(super::rpc::is_mutating_peer_rpc(&body(json!({
        "action": "attach", "linkId": "lnk_00000000000000ab", "apiKeyId": "key_1",
        "key": "ocx_data_0123456789abcdef0123456789abcdef01234567",
        "tunnelPort": 19200, "homeListenerPort": 4510
    }))));
    assert!(super::rpc::is_mutating_peer_rpc(&body(
        json!({"action": "detach", "linkId": "lnk_00000000000000ab"})
    )));
    assert!(!super::rpc::is_mutating_peer_rpc(&body(
        json!({"action": "status"})
    )));
    assert!(super::rpc::KNOWN_PEER_RPC_OPS.contains(&"opencodex_child_link"));
}
