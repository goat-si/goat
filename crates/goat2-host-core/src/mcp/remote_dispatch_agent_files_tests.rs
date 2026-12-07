//! Lane AT PR 2: an agent's files on the owner (docs/design/agent-attachments.md "Remote target"):
//! a grant prepared for one operation of one caller, offers and chunks under it, and the operation
//! that names the uploads, checked against that grant.

use super::*;
use crate::core::bot_work_kind_tests::{make_host, selection};
use base64::Engine as _;
use goat2_host_peer::rpc::{AgentAttachmentManifestEntry, AgentAttachmentOp};

const BYTES: &[u8] = b"log line one\nlog line two\n";
const PEER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct BoundPeer;
#[async_trait::async_trait]
impl PeerDialer for BoundPeer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer("unused".into()))
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == PEER
    }
}

fn peer() -> Peer {
    Peer {
        node_id: PEER.into(),
        name: "origin".into(),
    }
}

async fn rpc(host: &Host, n: &str, body: PeerRpcBody) -> PeerRpcResponse {
    handle_peer_rpc(
        host,
        &peer(),
        PeerRpcRequest {
            brain_fence: None,
            req_id: format!("rpc-{n}"),
            body,
        },
    )
    .await
}

fn manifest() -> Vec<AgentAttachmentManifestEntry> {
    vec![AgentAttachmentManifestEntry {
        name: "build.log".into(),
        size_bytes: BYTES.len() as u64,
        sha256: sha(BYTES),
    }]
}

fn launch(
    dir: &std::path::Path,
    caller: &str,
    corr: &str,
    key: &str,
    files: AgentFiles,
) -> PeerRpcBody {
    PeerRpcBody::LaunchThread {
        caller_thread_id: ThreadId::new(caller),
        caller_runtime_mode: RuntimeMode::FullAccess,
        correlation_id: corr.into(),
        work_kind: RemoteWorkKind::Launch,
        title: "With a file".into(),
        project_id: None,
        cwd: Some(dir.display().to_string()),
        scratch: None,
        model_selection: Some(selection()),
        fallback_model_selection: None,
        runtime_mode: Some(RuntimeMode::FullAccess),
        workspace_strategy: None,
        message: None,
        notify_on_completion: false,
        report_delivery: ReportDeliveryMode::None,
        client_request_id: Some(key.into()),
        caller_thread_title: None,
        launched_by: None,
        bot_work_kind: None,
        interaction_mode: None,
        grant: files.grant,
        attachments: files.attachments,
    }
}

/// Prepare + offer + one chunk for a launch: the grant and the staged attachment.
async fn stage(
    host: &Host,
    caller: &str,
    corr: &str,
    key: &str,
) -> (String, goat2_contracts::ChatAttachment) {
    let prepared = rpc(
        host,
        "prepare",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new(caller),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: AgentAttachmentOp::Launch {
                correlation_id: corr.into(),
            },
            key: key.into(),
            manifest: manifest(),
        },
    )
    .await;
    assert!(prepared.ok, "{prepared:?}");
    let grant = prepared.value.unwrap()["grant"]
        .as_str()
        .unwrap()
        .to_owned();
    let offered = rpc(
        host,
        "offer",
        PeerRpcBody::AgentAttachmentOffer {
            grant: grant.clone(),
            index: 0,
            source_id: "f0".into(),
            attachment: UiAttachmentMeta {
                kind: "file".into(),
                name: "build.log".into(),
                mime_type: "text/plain".into(),
                size_bytes: BYTES.len() as u64,
            },
            sha256: sha(BYTES),
        },
    )
    .await;
    assert!(offered.ok, "{offered:?}");
    let attachment_id = offered.value.unwrap()["attachmentId"]
        .as_str()
        .unwrap()
        .to_owned();
    let stored = rpc(
        host,
        "chunk",
        PeerRpcBody::AgentAttachmentChunk {
            grant: grant.clone(),
            attachment_id,
            offset: 0,
            data: base64::engine::general_purpose::STANDARD.encode(BYTES),
            last: true,
        },
    )
    .await;
    assert!(stored.ok, "{stored:?}");
    let attachment: goat2_contracts::ChatAttachment =
        serde_json::from_value(stored.value.unwrap()["stored"].clone()).unwrap();
    (grant, attachment)
}

#[tokio::test]
async fn a_staged_file_reaches_the_launched_threads_first_input() {
    // The host-handler test of remote_dispatch.attachments/1: advertised, and handled below.
    assert!(
        goat2_host_peer::peer::MESH_CAPABILITIES
            .contains(&goat2_host_peer::peer::MESH_CAP_REMOTE_ATTACHMENTS)
    );
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let (grant, attachment) = stage(&host, "thr_origin", "corr-1", "k-1").await;
    let reply = rpc(
        &host,
        "launch",
        launch(
            dir.path(),
            "thr_origin",
            "corr-1",
            "k-1",
            AgentFiles {
                grant: Some(grant),
                attachments: vec![attachment],
            },
        ),
    )
    .await;
    assert!(reply.ok, "{reply:?}");
    let tid = ThreadId::new(reply.value.unwrap()["threadId"].as_str().unwrap());
    let inputs: Vec<_> = host
        .inner
        .store
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i),
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 1, "an attachment-only launch starts its run");
    let a = &inputs[0].attachments[0];
    let blob = a.blob.as_ref().expect("bound blob");
    let bytes = std::fs::read(
        dir.path()
            .join("threads")
            .join(tid.as_str())
            .join(&blob.path),
    )
    .unwrap();
    assert_eq!(sha(&bytes), sha(BYTES), "the bytes the sender hashed");
    // The launch is done: preparing it again moves nothing.
    let again = rpc(
        &host,
        "prepare-again",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new("thr_origin"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: AgentAttachmentOp::Launch {
                correlation_id: "corr-1b".into(),
            },
            key: "k-1".into(),
            manifest: manifest(),
        },
    )
    .await;
    assert_eq!(again.value.unwrap()["done"], json!(true));
}

#[tokio::test]
async fn a_grant_is_good_only_for_its_own_caller_and_operation() {
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let (grant, attachment) = stage(&host, "thr_origin", "corr-2", "k-2").await;
    let before = host.inner.store.cards().len();
    for (caller, corr, key) in [
        ("thr_other", "corr-2", "k-2"),
        ("thr_origin", "corr-other", "k-2"),
        ("thr_origin", "corr-2", "k-other"),
    ] {
        let reply = rpc(
            &host,
            "steal",
            launch(
                dir.path(),
                caller,
                corr,
                key,
                AgentFiles {
                    grant: Some(grant.clone()),
                    attachments: vec![attachment.clone()],
                },
            ),
        )
        .await;
        assert!(!reply.ok);
        assert_eq!(reply.error.unwrap().reason, "attachment_not_granted");
    }
    // An upload id with no grant at all.
    let reply = rpc(
        &host,
        "nogrant",
        launch(
            dir.path(),
            "thr_origin",
            "corr-2",
            "k-2",
            AgentFiles {
                grant: None,
                attachments: vec![attachment],
            },
        ),
    )
    .await;
    assert_eq!(reply.error.unwrap().reason, "attachment_not_granted");
    assert_eq!(
        host.inner.store.cards().len(),
        before,
        "nothing was launched"
    );
}

#[tokio::test]
async fn offers_must_match_the_manifest_and_reports_wait_for_their_flag() {
    let (host, _dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let prepared = rpc(
        &host,
        "p",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new("thr_origin"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: AgentAttachmentOp::Launch {
                correlation_id: "corr-3".into(),
            },
            key: "k-3".into(),
            manifest: manifest(),
        },
    )
    .await;
    let grant = prepared.value.unwrap()["grant"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = rpc(
        &host,
        "o",
        PeerRpcBody::AgentAttachmentOffer {
            grant,
            index: 0,
            source_id: "f0".into(),
            attachment: UiAttachmentMeta {
                kind: "file".into(),
                name: "other.bin".into(),
                mime_type: "application/octet-stream".into(),
                size_bytes: 99,
            },
            sha256: sha(b"other"),
        },
    )
    .await;
    assert_eq!(other.error.unwrap().reason, "invalid_request");
    let report = rpc(
        &host,
        "r",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new("thr_origin"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: AgentAttachmentOp::Report {
                correlation_id: "corr-3".into(),
                remote_thread_id: ThreadId::new("thr_remote"),
            },
            key: "k-3".into(),
            manifest: manifest(),
        },
    )
    .await;
    assert_eq!(report.error.unwrap().reason, "not_supported");
    // A send to a thread the caller did not launch (and the peer may not write) gets no grant.
    let send = rpc(
        &host,
        "s",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new("thr_origin"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: AgentAttachmentOp::Send {
                thread_id: ThreadId::new("thr_not_theirs"),
            },
            key: "k-4".into(),
            manifest: manifest(),
        },
    )
    .await;
    assert!(!send.ok, "{send:?}");
}
