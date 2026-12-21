//! Adversarial C4 regression tests for remote thread start attachments:
//! 1. TOCTOU race with an unsettled receipt reservation cannot bypass peer draft ownership.
//! 2. Spoofing `mesh-start-<sha256(peer)>` via local/WS `create_attachment_upload_url` cannot forge `peer_owner`.
//! 3. Pre-`UiStartThread` attachment refusals (e.g. `payload_too_large`) are passing so retrying
//!    with the same `clientRequestId` runs again and succeeds once the condition clears.

use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    AttachmentUploadRequest, ChatAttachment, ClientFrame, MachineRef, ModelSelection, RuntimeMode,
    ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcRequest, RemoteDialError, UiStartRequest,
    handle_peer_rpc_with_access,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use tokio::sync::mpsc;

type PeerAccept = mpsc::Sender<(PeerIo, Peer)>;

struct Node {
    _dir: tempfile::TempDir,
    host: Host,
    streams: PeerAccept,
    _server: tokio::task::JoinHandle<()>,
}

struct Loopback {
    caller: Peer,
    peers: Mutex<HashMap<String, (String, PeerAccept)>>,
}

#[async_trait]
impl PeerDialer for Loopback {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.peers
            .lock()
            .unwrap()
            .get(device_id)
            .map(|(n, _)| n.clone())
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (node, tx) = self
            .peers
            .lock()
            .unwrap()
            .get(host)
            .cloned()
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.into()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((peer_io(Vec::new(), server), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable(format!("peer '{host}' closed")))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: node.clone(),
            peer_name: host.into(),
            expect_device: Some(node),
        })
    }
}

fn machine(node_id: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap()
}

fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    }
}

async fn make_node(node_id: &str, members: &[&str]) -> Node {
    make_node_with_seed(node_id, members, None).await
}

async fn make_node_with_seed(
    node_id: &str,
    members: &[&str],
    ui_receipts_json: Option<serde_json::Value>,
) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    if let Some(state_json) = ui_receipts_json {
        let rd = path.join("remote-dispatch");
        std::fs::create_dir_all(&rd).unwrap();
        std::fs::write(
            rd.join("state.json"),
            serde_json::to_vec(&state_json).unwrap(),
        )
        .unwrap();
    }
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(machine(node_id));
    host.start(&[]).await.unwrap();
    let access = PeerAccess::new(node_id);
    access.set_members(
        members
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access, WsOptions::default());
    Node {
        _dir: dir,
        host,
        streams,
        _server: tokio::spawn(serve_peers(rx, router)),
    }
}

async fn upload_local_draft(host: &Host, key: &str, name: &str, bytes: &[u8]) -> ChatAttachment {
    let url = host
        .command(ClientFrame::CreateAttachmentUploadUrl {
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: None,
            attachment: AttachmentUploadRequest::File {
                name: name.into(),
                mime_type: "text/plain".into(),
                size_bytes: bytes.len() as u64,
            },
        })
        .await
        .unwrap()
        .attachment_upload
        .unwrap();
    let token = url
        .relative_url
        .strip_prefix("/api/attachments/upload/")
        .unwrap()
        .to_owned();
    host.attachment_uploads()
        .put(
            token,
            Some(bytes.len() as u64),
            axum::body::Body::from(bytes.to_vec()),
        )
        .await
        .unwrap()
}

fn direct_ui_start(key: &str, attachments: Option<Vec<ChatAttachment>>) -> UiStartRequest {
    UiStartRequest {
        client_request_id: key.into(),
        title: Some("Adv".into()),
        model_selection: test_model(),
        runtime_mode: Some(RuntimeMode::Auto),
        interaction_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("hi".into()),
        project_id: None,
        workspace_strategy: None,
        attachments,
    }
}

#[tokio::test]
async fn unsettled_receipt_reservation_cannot_bypass_peer_attachment_ownership() {
    // Seed an in-flight unsettled reservation (`reply: null`) for peer-b's key, matching the
    // TOCTOU window while a concurrent stream is executing and before it removes on refusal.
    let seeded = serde_json::json!({
        "uiLaunchReceipts": {
            "peer-b:ui:race-cid": {
                "fingerprint": "different-or-in-flight",
                "reply": null
            }
        }
    });
    let owner = make_node_with_seed("peer-a", &["peer-b"], Some(seeded)).await;
    let before = owner.host.store().cards().len();
    let victim_draft =
        upload_local_draft(&owner.host, "victim-key", "secret.txt", b"top-secret").await;

    let peer_b = Peer {
        node_id: "peer-b".into(),
        name: "peer-b".into(),
    };
    let access = Arc::new({
        let a = PeerAccess::new("peer-a");
        a.set_members(["peer-b"].into_iter().map(str::to_owned).collect());
        a
    });
    let resp = handle_peer_rpc_with_access(
        &owner.host,
        &peer_b,
        PeerRpcRequest::new(
            "req-toctou",
            PeerRpcBody::UiStartThread {
                request: direct_ui_start("race-cid", Some(vec![victim_draft])),
            },
        ),
        Some(&access),
    )
    .await;
    assert!(
        !resp.ok,
        "unsettled receipt must never skip attachment ownership check"
    );
    assert_eq!(
        resp.error.as_ref().map(|e| e.reason.as_str()),
        Some("not_allowed")
    );
    assert_eq!(owner.host.store().cards().len(), before);
}

#[tokio::test]
async fn spoofed_mesh_start_prefix_on_local_ws_upload_is_rejected_by_peer_start() {
    let owner = make_node("peer-a", &["peer-b"]).await;
    let before = owner.host.store().cards().len();

    // A WS/local client crafts a clientRequestId matching peer-b's mesh-start prefix.
    let spoofed_key = format!(
        "{}deadbeef.0",
        goat2_host_ports::mcp::remote_attachments::ui_start_peer_prefix("peer-b")
    );
    let spoofed_draft =
        upload_local_draft(&owner.host, &spoofed_key, "spoof.txt", b"local-ws-bytes").await;

    let peer_b = Peer {
        node_id: "peer-b".into(),
        name: "peer-b".into(),
    };
    let access = Arc::new({
        let a = PeerAccess::new("peer-a");
        a.set_members(["peer-b"].into_iter().map(str::to_owned).collect());
        a
    });
    let resp = handle_peer_rpc_with_access(
        &owner.host,
        &peer_b,
        PeerRpcRequest::new(
            "req-spoof",
            PeerRpcBody::UiStartThread {
                request: direct_ui_start("spoof-cid", Some(vec![spoofed_draft])),
            },
        ),
        Some(&access),
    )
    .await;
    assert!(
        !resp.ok,
        "local/WS draft with spoofed mesh-start prefix must have peer_owner=None and be rejected"
    );
    assert_eq!(
        resp.error.as_ref().map(|e| e.reason.as_str()),
        Some("not_allowed")
    );
    assert_eq!(owner.host.store().cards().len(), before);
}

#[tokio::test]
async fn pre_start_attachment_refusal_is_passing_so_retry_succeeds_without_cached_error() {
    let owner = make_node("peer-a", &["peer-b"]).await;
    let sender = make_node("peer-b", &["peer-a"]).await;
    owner
        .host
        .remote_dispatch()
        .attachment_receiver()
        .set_size_limit_for_tests(16);
    let dialer = Arc::new(Loopback {
        caller: Peer {
            node_id: "peer-b".into(),
            name: "peer-b".into(),
        },
        peers: Mutex::new(HashMap::from([(
            "peer-a".into(),
            ("peer-a".into(), owner.streams.clone()),
        )])),
    });
    sender.host.set_peer_dialer(dialer);

    let big = upload_local_draft(&sender.host, "big-draft", "big.txt", &[b'x'; 64]).await;
    let err = sender
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            req_id: "same-cid".into(),
            client_request_id: "same-cid".into(),
            kind: ThreadKind::User,
            title: Some("Start".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            machine: Some(machine("peer-a")),
            model_selection: Some(test_model()),
            runtime_mode: Some(RuntimeMode::Auto),
            interaction_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("with big file".into()),
            attachments: Some(vec![big.clone()]),
            context_records: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect_err("oversized file must be rejected by owner limit before UiStartThread");
    assert_eq!(err.reason, "payload_too_large");

    // Because `forward_start` failures are `passing = true`, once the condition clears (owner
    // raises limit), retrying with the SAME client_request_id & args runs again and succeeds
    // instead of replaying a cached `payload_too_large`.
    owner
        .host
        .remote_dispatch()
        .attachment_receiver()
        .set_size_limit_for_tests(1024);
    let ok = sender
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            req_id: "same-cid-2".into(),
            client_request_id: "same-cid".into(),
            kind: ThreadKind::User,
            title: Some("Start".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            machine: Some(machine("peer-a")),
            model_selection: Some(test_model()),
            runtime_mode: Some(RuntimeMode::Auto),
            interaction_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("with big file".into()),
            attachments: Some(vec![big]),
            context_records: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("passing pre-start refusal must allow same-key retry once condition clears");
    assert!(ok.thread_id.is_some());
}
