//! Pen 2 integration & security tests for starting a remote thread with file/image attachments.

use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AttachmentImageMimeType, AttachmentUploadRequest, ChatAttachment, ClientFrame, LogEvent,
    MachineRef, ModelSelection, ProjectId, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcRequest, RemoteDialError, UiAttachmentMeta,
    UiStartRequest, handle_peer_rpc_with_access,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-remote-start-attachment-png";
const TXT: &[u8] = b"hello remote first turn file";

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

struct LegacyPeerDialer {
    sent_rpc: Arc<AtomicBool>,
    capabilities: Vec<String>,
}

#[async_trait]
impl PeerDialer for LegacyPeerDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        Some(device_id.to_owned())
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(65536);
        let (device, sent_rpc, capabilities) = (
            host.to_owned(),
            self.sent_rpc.clone(),
            self.capabilities.clone(),
        );
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "old".into(),
                },
                machine: machine(&device),
            };
            let txt = serde_json::to_string(&hello).unwrap();
            ws.send(Message::Text(txt.into())).await.unwrap();
            if matches!(ws.next().await, Some(Ok(Message::Text(_)))) {
                sent_rpc.store(true, Ordering::SeqCst);
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.into(),
            peer_name: host.into(),
            expect_device: None,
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

async fn node_with_clock(node_id: &str, members: &[&str], clock: Option<Arc<AtomicU64>>) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch));
    if let Some(clock) = clock {
        opts.upload_clock = Some(Arc::new(move || clock.load(Ordering::SeqCst)));
    }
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

async fn wired_pair(owner_members: &[&str], clock: Option<Arc<AtomicU64>>) -> (Node, Node) {
    let owner = node_with_clock("peer-a", owner_members, clock).await;
    let sender = node_with_clock("peer-b", &["peer-a"], None).await;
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
    (owner, sender)
}

async fn draft(
    host: &Host,
    key: &str,
    request: AttachmentUploadRequest,
    bytes: &[u8],
) -> ChatAttachment {
    let url = host
        .command(ClientFrame::CreateAttachmentUploadUrl {
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: None,
            attachment: request,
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

fn image_req(name: &str, bytes: &[u8]) -> AttachmentUploadRequest {
    AttachmentUploadRequest::Image {
        name: name.into(),
        mime_type: AttachmentImageMimeType::Png,
        size_bytes: bytes.len() as u64,
    }
}

fn file_req(name: &str, bytes: &[u8]) -> AttachmentUploadRequest {
    AttachmentUploadRequest::File {
        name: name.into(),
        mime_type: "text/plain".into(),
        size_bytes: bytes.len() as u64,
    }
}

fn start_frame(
    key: &str,
    text: Option<&str>,
    attachments: Vec<ChatAttachment>,
    project_id: Option<ProjectId>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        req_id: key.into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: Some("Remote attach start".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        machine: Some(machine("peer-a")),
        model_selection: Some(test_model()),
        runtime_mode: Some(RuntimeMode::Auto),
        interaction_mode: None,
        cwd: Some("/tmp".into()),
        text: text.map(str::to_owned),
        attachments: Some(attachments),
        context_records: None,
        mode: None,
        workspace_strategy: None,
        project_id,
    }
}

fn direct_ui_start(key: &str, attachments: Option<Vec<ChatAttachment>>) -> UiStartRequest {
    UiStartRequest {
        client_request_id: key.into(),
        title: Some("Direct".into()),
        model_selection: test_model(),
        runtime_mode: Some(RuntimeMode::Auto),
        interaction_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("direct".into()),
        project_id: None,
        workspace_strategy: None,
        attachments,
    }
}

fn accepted_inputs(host: &Host, thread_id: &ThreadId) -> Vec<(String, Vec<ChatAttachment>)> {
    host.store()
        .read_after(thread_id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) => Some((input.text, input.attachments)),
            _ => None,
        })
        .collect()
}

#[test]
fn ui_start_wire_omits_attachments_when_none_and_supports_draft_offer_without_thread_id() {
    let without = serde_json::to_value(direct_ui_start("k1", None)).unwrap();
    assert!(without.get("attachments").is_none());
    let offer = PeerRpcRequest::new(
        "r1",
        PeerRpcBody::UiAttachmentOffer {
            thread_id: None,
            source_id: "s-1".into(),
            attachment: UiAttachmentMeta {
                kind: "file".into(),
                name: "a.txt".into(),
                mime_type: "text/plain".into(),
                size_bytes: 3,
            },
            sha256: "0".repeat(64),
        },
    );
    let wire = serde_json::to_value(&offer).unwrap();
    assert!(wire["body"].get("threadId").is_none());
    let parsed: PeerRpcRequest = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        parsed.body,
        PeerRpcBody::UiAttachmentOffer {
            thread_id: None,
            ..
        }
    ));
}

#[tokio::test]
async fn remote_start_forwards_image_and_file_attachments() {
    let (owner, sender) = wired_pair(&["peer-b"], None).await;
    let img = draft(&sender.host, "d-img", image_req("shot.png", PNG), PNG).await;
    let doc = draft(&sender.host, "d-txt", file_req("notes.txt", TXT), TXT).await;

    let reply = sender
        .host
        .command(start_frame(
            "start-both",
            Some("please inspect"),
            vec![img.clone(), doc.clone()],
            None,
        ))
        .await
        .expect("remote start with image + file must succeed");

    let tid = reply.thread_id.expect("created threadId");
    let inputs = accepted_inputs(&owner.host, &tid);
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].0, "please inspect");
    assert_eq!(inputs[0].1.len(), 2);
    assert_eq!(inputs[0].1[0].name, "shot.png");
    assert_eq!(inputs[0].1[1].name, "notes.txt");
    assert_ne!(inputs[0].1[0].id, img.id);
    assert_ne!(inputs[0].1[1].id, doc.id);

    for (att, expected) in [(&inputs[0].1[0], PNG), (&inputs[0].1[1], TXT)] {
        let rel = att.blob.as_ref().expect("blob").path.as_str();
        let path = owner
            ._dir
            .path()
            .join("threads")
            .join(tid.as_str())
            .join(rel);
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }

    // #6592: after remote start succeeds, mobile calls delete_attachment_upload (`attachments.delete`)
    // on the paired host so the eager draft uploads are removed immediately without warnings.
    for (idx, local_draft) in [&img, &doc].into_iter().enumerate() {
        let rel = local_draft.blob.as_ref().expect("draft blob").path.as_str();
        let draft_path = sender._dir.path().join("attachment-uploads").join(rel);
        assert!(
            draft_path.exists(),
            "draft upload stays until client deletes it"
        );
        sender
            .host
            .command(ClientFrame::DeleteAttachmentUpload {
                req_id: format!("del-req-{idx}"),
                client_request_id: format!("del-key-{idx}"),
                attachment_id: local_draft.id.clone(),
            })
            .await
            .expect("delete_attachment_upload must remove eager draft upload on paired host");
        assert!(
            !draft_path.exists(),
            "paired host draft upload {} must be removed after delete_attachment_upload",
            draft_path.display()
        );
        // Repeating with a fresh request id stays idempotent.
        sender
            .host
            .command(ClientFrame::DeleteAttachmentUpload {
                req_id: format!("del-req-repeat-{idx}"),
                client_request_id: format!("del-key-repeat-{idx}"),
                attachment_id: local_draft.id.clone(),
            })
            .await
            .expect("repeat delete_attachment_upload must succeed idempotently");
    }
}

#[tokio::test]
async fn remote_start_supports_attachments_only_with_none_or_empty_text() {
    let (owner, sender) = wired_pair(&["peer-b"], None).await;
    let img1 = draft(&sender.host, "d-only-1", image_req("a.png", PNG), PNG).await;
    let r1 = sender
        .host
        .command(start_frame("only-none", None, vec![img1], None))
        .await
        .expect("attachments-only with text: None must succeed");
    let in1 = accepted_inputs(&owner.host, r1.thread_id.as_ref().unwrap());
    assert_eq!(
        (in1.len(), in1[0].0.as_str(), in1[0].1[0].name.as_str()),
        (1, "", "a.png")
    );

    let img2 = draft(&sender.host, "d-only-2", image_req("b.png", PNG), PNG).await;
    let r2 = sender
        .host
        .command(start_frame("only-empty", Some(""), vec![img2], None))
        .await
        .expect("attachments-only with text: Some(\"\") must succeed");
    let in2 = accepted_inputs(&owner.host, r2.thread_id.as_ref().unwrap());
    assert_eq!(
        (in2.len(), in2[0].0.as_str(), in2[0].1[0].name.as_str()),
        (1, "", "b.png")
    );
}

#[tokio::test]
async fn remote_start_refuses_older_peer_without_start_attachments_capability() {
    let sender = node_with_clock("peer-b", &["peer-a"], None).await;
    let sent_rpc = Arc::new(AtomicBool::new(false));
    sender.host.set_peer_dialer(Arc::new(LegacyPeerDialer {
        sent_rpc: sent_rpc.clone(),
        capabilities: vec![
            "remote_dispatch/1".into(),
            "ui_start_thread/1".into(),
            "ui_thread_control.attachments/1".into(),
        ],
    }));

    let img = draft(&sender.host, "d-old", image_req("shot.png", PNG), PNG).await;
    let err = sender
        .host
        .command(start_frame("start-old", Some("with img"), vec![img], None))
        .await
        .expect_err("older peer without ui_start_thread.attachments/1 must be refused");
    assert_eq!(err.reason, "not_available");
    assert!(!sent_rpc.load(Ordering::SeqCst));
}

#[tokio::test]
async fn remote_start_rejects_unowned_or_forged_attachments_fail_closed() {
    let (owner, sender) = wired_pair(&["peer-b", "peer-c"], None).await;
    let before = owner.host.store().cards().len();

    let fake_att = ChatAttachment {
        kind: goat2_contracts::ChatAttachmentType::File,
        id: "att_forged".into(),
        name: "secret.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: 10,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let err = sender
        .host
        .command(start_frame("forged", Some("steal"), vec![fake_att], None))
        .await
        .expect_err("forged attachment id must be rejected");
    assert_eq!(err.reason, "attachment_not_uploaded");
    assert_eq!(owner.host.store().cards().len(), before);

    let owner_local = draft(&owner.host, "owner-draft", file_req("priv.txt", TXT), TXT).await;
    let peer_b = Peer {
        node_id: "peer-b".into(),
        name: "peer-b".into(),
    };
    let peer_c = Peer {
        node_id: "peer-c".into(),
        name: "peer-c".into(),
    };
    let access = Arc::new({
        let a = PeerAccess::new("peer-a");
        a.set_members(
            ["peer-b", "peer-c"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        );
        a
    });

    // peer-b cannot bind owner's local draft.
    let steal_local = handle_peer_rpc_with_access(
        &owner.host,
        &peer_b,
        PeerRpcRequest::new(
            "req-local",
            PeerRpcBody::UiStartThread {
                request: direct_ui_start("steal-local", Some(vec![owner_local])),
            },
        ),
        Some(&access),
    )
    .await;
    assert_eq!(
        steal_local.error.as_ref().map(|e| e.reason.as_str()),
        Some("not_allowed")
    );
    assert_eq!(owner.host.store().cards().len(), before);

    // Cross-peer isolation: peer-c stages a draft on owner; peer-b cannot bind peer-c's draft.
    let sha: String = {
        use sha2::{Digest, Sha256};
        Sha256::digest(TXT)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let offer = handle_peer_rpc_with_access(
        &owner.host,
        &peer_c,
        PeerRpcRequest::new(
            "req-c-offer",
            PeerRpcBody::UiAttachmentOffer {
                thread_id: None,
                source_id: "src-c".into(),
                attachment: UiAttachmentMeta {
                    kind: "file".into(),
                    name: "c.txt".into(),
                    mime_type: "text/plain".into(),
                    size_bytes: TXT.len() as u64,
                },
                sha256: sha,
            },
        ),
        Some(&access),
    )
    .await;
    let att_id = offer.value.unwrap()["attachmentId"]
        .as_str()
        .unwrap()
        .to_owned();
    let chunk = handle_peer_rpc_with_access(
        &owner.host,
        &peer_c,
        PeerRpcRequest::new(
            "req-c-chunk",
            PeerRpcBody::UiAttachmentChunk {
                thread_id: None,
                attachment_id: att_id,
                offset: 0,
                data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TXT),
                last: true,
            },
        ),
        Some(&access),
    )
    .await;
    let peer_c_att: ChatAttachment =
        serde_json::from_value(chunk.value.unwrap()["stored"].clone()).unwrap();
    let steal_c = handle_peer_rpc_with_access(
        &owner.host,
        &peer_b,
        PeerRpcRequest::new(
            "req-steal-c",
            PeerRpcBody::UiStartThread {
                request: direct_ui_start("steal-c", Some(vec![peer_c_att])),
            },
        ),
        Some(&access),
    )
    .await;
    assert_eq!(
        steal_c.error.as_ref().map(|e| e.reason.as_str()),
        Some("not_allowed")
    );
    assert_eq!(owner.host.store().cards().len(), before);
}

#[tokio::test]
async fn remote_start_attachments_idempotent_retry_and_failed_start_cleanup() {
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let (owner, sender) = wired_pair(&["peer-b"], Some(clock.clone())).await;
    let before = owner.host.store().cards().len();
    let img = draft(&sender.host, "d-idem", image_req("shot.png", PNG), PNG).await;

    let refused = sender
        .host
        .command(start_frame(
            "bad-proj",
            Some("hi"),
            vec![img.clone()],
            Some(ProjectId::new("proj-missing")),
        ))
        .await
        .expect_err("missing project must fail");
    assert_eq!(refused.reason, "project_not_found");
    assert_eq!(owner.host.store().cards().len(), before);

    clock.fetch_add(25 * 60 * 60 * 1000, Ordering::SeqCst);
    assert!(owner.host.attachment_uploads().sweep().uploads >= 1);

    let first = sender
        .host
        .command(start_frame(
            "retry-key",
            Some("first"),
            vec![img.clone()],
            None,
        ))
        .await
        .expect("first start succeeds");
    let second = sender
        .host
        .command(start_frame(
            "retry-key",
            Some("first"),
            vec![img.clone()],
            None,
        ))
        .await
        .expect("retry with same key replays cleanly");
    assert_eq!(first.thread_id, second.thread_id);
    assert_eq!(owner.host.store().cards().len(), before + 1);

    let third = sender
        .host
        .command(start_frame("second-key", Some("second"), vec![img], None))
        .await
        .expect("new clientRequestId with same local draft gets fresh remote draft");
    assert_ne!(third.thread_id, first.thread_id);
    assert_eq!(owner.host.store().cards().len(), before + 2);
}
