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
    // Another caller or another key; another correlation id under the same caller and key is the
    // same launch retried, which the grant is for.
    for (caller, corr, key) in [
        ("thr_other", "corr-2", "k-2"),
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
async fn offers_must_match_the_manifest_and_unknown_reports_get_no_grant() {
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
    assert_eq!(report.error.unwrap().reason, "not_authorized");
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

/// Prepare + offer + chunk of each file for `operation` under `key`: the grant and the stored
/// attachments, in order.
async fn stage_files(
    host: &Host,
    caller: &str,
    operation: AgentAttachmentOp,
    key: &str,
    files: &[(&str, &[u8])],
) -> Result<(String, Vec<goat2_contracts::ChatAttachment>), PeerRpcError> {
    let manifest: Vec<AgentAttachmentManifestEntry> = files
        .iter()
        .map(|(name, bytes)| AgentAttachmentManifestEntry {
            name: (*name).into(),
            size_bytes: bytes.len() as u64,
            sha256: sha(bytes),
        })
        .collect();
    let prepared = rpc(
        host,
        "prepare",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new(caller),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation,
            key: key.into(),
            manifest,
        },
    )
    .await;
    if !prepared.ok {
        return Err(prepared.error.unwrap());
    }
    let grant = prepared.value.unwrap()["grant"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut out = Vec::new();
    for (index, (name, bytes)) in files.iter().enumerate() {
        let offered = rpc(
            host,
            "offer",
            PeerRpcBody::AgentAttachmentOffer {
                grant: grant.clone(),
                index: index as u32,
                source_id: format!("f{index}"),
                attachment: UiAttachmentMeta {
                    kind: "file".into(),
                    name: (*name).into(),
                    mime_type: "text/plain".into(),
                    size_bytes: bytes.len() as u64,
                },
                sha256: sha(bytes),
            },
        )
        .await;
        if !offered.ok {
            return Err(offered.error.unwrap());
        }
        let value = offered.value.unwrap();
        if let Some(stored) = value.get("stored").filter(|v| !v.is_null()) {
            out.push(serde_json::from_value(stored.clone()).unwrap());
            continue;
        }
        let chunk = rpc(
            host,
            "chunk",
            PeerRpcBody::AgentAttachmentChunk {
                grant: grant.clone(),
                attachment_id: value["attachmentId"].as_str().unwrap().to_owned(),
                offset: 0,
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
                last: true,
            },
        )
        .await;
        if !chunk.ok {
            return Err(chunk.error.unwrap());
        }
        out.push(serde_json::from_value(chunk.value.unwrap()["stored"].clone()).unwrap());
    }
    Ok((grant, out))
}

fn launch_op(corr: &str) -> AgentAttachmentOp {
    AgentAttachmentOp::Launch {
        correlation_id: corr.into(),
    }
}

#[tokio::test]
async fn changed_bytes_under_one_key_and_swapped_files_are_refused() {
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    // A first attempt staged a.log, then failed before its launch.
    stage_files(
        &host,
        "thr_origin",
        launch_op("c-1"),
        "k-x",
        &[("a.log", b"first bytes")],
    )
    .await
    .unwrap();
    // The retry (another attempt, another correlation id) with other bytes under the same key.
    let changed = stage_files(
        &host,
        "thr_origin",
        launch_op("c-2"),
        "k-x",
        &[("a.log", b"other bytes")],
    )
    .await
    .unwrap_err();
    assert_eq!(changed.reason, "idempotency_conflict");
    // Two files staged in order cannot be named in another order.
    let (grant, staged) = stage_files(
        &host,
        "thr_origin",
        launch_op("c-3"),
        "k-y",
        &[("one.log", b"one"), ("two.log", b"two")],
    )
    .await
    .unwrap();
    let swapped = rpc(
        &host,
        "swap",
        launch(
            dir.path(),
            "thr_origin",
            "c-3",
            "k-y",
            AgentFiles {
                grant: Some(grant),
                attachments: vec![staged[1].clone(), staged[0].clone()],
            },
        ),
    )
    .await;
    assert_eq!(swapped.error.unwrap().reason, "attachment_not_granted");
}

#[tokio::test]
async fn a_launch_retry_after_a_crash_finishes_the_same_thread_with_its_own_files() {
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let (grant, staged) = stage_files(
        &host,
        "thr_origin",
        launch_op("c-1"),
        "k-r",
        &[("build.log", BYTES)],
    )
    .await
    .unwrap();
    let first = rpc(
        &host,
        "l1",
        launch(
            dir.path(),
            "thr_origin",
            "c-1",
            "k-r",
            AgentFiles {
                grant: Some(grant),
                attachments: staged,
            },
        ),
    )
    .await;
    assert!(first.ok, "{first:?}");
    let tid = first.value.unwrap()["threadId"]
        .as_str()
        .unwrap()
        .to_owned();
    // The owner died after the thread took its input, before its receipt was final: the
    // reservation it made before the thread existed is what is on disk.
    let dedupe = format!("{PEER}:thr_origin:launch:k-r");
    let reserved = {
        let mut state = host.inner.remote_dispatch.state.lock().unwrap();
        let receipt = state.persisted.launch_receipts.get_mut(&dedupe).unwrap();
        receipt.response = json!({ "pending": true });
        receipt.attachments.clone()
    };
    assert_eq!(reserved, manifest_digest(&manifest()), "files reserved");
    let cards = host.inner.store.cards().len();
    // A retry that names no files, or other files, does not finish it.
    let bare = rpc(
        &host,
        "l2",
        launch(
            dir.path(),
            "thr_origin",
            "c-2",
            "k-r",
            AgentFiles::default(),
        ),
    )
    .await;
    assert_eq!(bare.error.unwrap().reason, "idempotency_mismatch");
    let other = stage_files(
        &host,
        "thr_origin",
        launch_op("c-3"),
        "k-r",
        &[("b.log", b"other")],
    )
    .await
    .unwrap_err();
    assert_eq!(other.reason, "idempotency_mismatch");
    // The sender's retry prepares its files again (a reservation is not done) and finishes it.
    let (grant, staged) = stage_files(
        &host,
        "thr_origin",
        launch_op("c-4"),
        "k-r",
        &[("build.log", BYTES)],
    )
    .await
    .unwrap();
    let retry = rpc(
        &host,
        "l3",
        launch(
            dir.path(),
            "thr_origin",
            "c-4",
            "k-r",
            AgentFiles {
                grant: Some(grant.clone()),
                attachments: staged,
            },
        ),
    )
    .await;
    assert!(retry.ok, "{retry:?}");
    assert_eq!(
        retry.value.unwrap()["threadId"],
        json!(tid),
        "the same thread"
    );
    assert_eq!(host.inner.store.cards().len(), cards, "no second thread");
    let inputs = host
        .inner
        .store
        .read_after(&ThreadId::new(&tid), 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(inputs, 1, "its first input once");
    assert!(
        host.inner
            .remote_dispatch
            .attachment_receiver()
            .grant(PEER, &grant)
            .is_none(),
        "the unused grant ends"
    );
    let receipt = host
        .inner
        .remote_dispatch
        .state
        .lock()
        .unwrap()
        .persisted
        .launch_receipts
        .get(&dedupe)
        .cloned()
        .unwrap();
    assert!(!receipt_pending(&receipt), "final");
    assert_eq!(receipt.attachments, reserved, "the original files are kept");
    // Final: the same files are done, other files a mismatch.
    let again = rpc(
        &host,
        "prepare-again",
        PeerRpcBody::AgentAttachmentPrepare {
            caller_thread_id: ThreadId::new("thr_origin"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            operation: launch_op("c-5"),
            key: "k-r".into(),
            manifest: manifest(),
        },
    )
    .await;
    assert_eq!(again.value.unwrap()["done"], json!(true));
    let other = stage_files(
        &host,
        "thr_origin",
        launch_op("c-6"),
        "k-r",
        &[("b.log", b"other")],
    )
    .await
    .unwrap_err();
    assert_eq!(other.reason, "idempotency_mismatch");
}

#[tokio::test]
async fn a_pending_launch_refuses_other_arguments_and_keeps_its_reservation() {
    let (host, dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    // A first attempt reserved the key and crashed before its thread existed.
    let (grant, staged) = stage_files(
        &host,
        "thr_origin",
        launch_op("c-1"),
        "k-p",
        &[("a.log", BYTES)],
    )
    .await
    .unwrap();
    let first = rpc(
        &host,
        "l1",
        launch(
            dir.path(),
            "thr_origin",
            "c-1",
            "k-p",
            AgentFiles {
                grant: Some(grant),
                attachments: staged,
            },
        ),
    )
    .await;
    assert!(first.ok, "{first:?}");
    let dedupe = format!("{PEER}:thr_origin:launch:k-p");
    let original = {
        let mut state = host.inner.remote_dispatch.state.lock().unwrap();
        let receipt = state.persisted.launch_receipts.get_mut(&dedupe).unwrap();
        receipt.response = json!({ "pending": true });
        receipt.clone()
    };
    // The same key with another title (another message, model or workspace alike) and the same
    // files: refused before anything is staged or recovered.
    let (grant, staged) = stage_files(
        &host,
        "thr_origin",
        launch_op("c-2"),
        "k-p",
        &[("a.log", BYTES)],
    )
    .await
    .unwrap();
    let mut changed = launch(
        dir.path(),
        "thr_origin",
        "c-2",
        "k-p",
        AgentFiles {
            grant: Some(grant),
            attachments: staged,
        },
    );
    if let PeerRpcBody::LaunchThread { title, message, .. } = &mut changed {
        *title = "Another launch".into();
        *message = Some("other work".into());
    }
    let refused = rpc(&host, "l2", changed).await;
    assert_eq!(refused.error.unwrap().reason, "idempotency_mismatch");
    let kept = host
        .inner
        .remote_dispatch
        .state
        .lock()
        .unwrap()
        .persisted
        .launch_receipts
        .get(&dedupe)
        .cloned()
        .unwrap();
    assert_eq!(kept.fingerprint, original.fingerprint, "not overwritten");
    assert!(receipt_pending(&kept));
    assert_eq!(kept.attachments, original.attachments);
}

#[tokio::test]
async fn a_peer_at_its_grant_limit_waits_and_abandoned_grants_make_room() {
    let (host, _dir) = make_host().await;
    host.set_peer_dialer(Arc::new(BoundPeer));
    let mut grants = Vec::new();
    for n in 0..4 {
        let (grant, _) = stage_files(
            &host,
            "thr_origin",
            launch_op(&format!("c-{n}")),
            &format!("k-{n}"),
            &[("a.log", BYTES)],
        )
        .await
        .unwrap_or_else(|e| panic!("grant {n}: {e:?}"));
        grants.push(grant);
    }
    // Four transfers in use: a fifth operation waits, and none of the four is broken.
    let busy = stage_files(
        &host,
        "thr_origin",
        launch_op("c-4"),
        "k-4",
        &[("a.log", BYTES)],
    )
    .await
    .unwrap_err();
    assert_eq!(busy.reason, "busy");
    assert!(busy.retryable);
    let receiver = host.inner.remote_dispatch.attachment_receiver();
    for grant in &grants {
        assert!(receiver.grant(PEER, grant).is_some(), "{grant} kept");
    }
    // Abandoned ones (nothing used them for minutes) make room.
    receiver.age_grants_for_tests(Duration::from_secs(3 * 60));
    for n in 4..6 {
        stage_files(
            &host,
            "thr_origin",
            launch_op(&format!("c-{n}")),
            &format!("k-{n}"),
            &[("a.log", BYTES)],
        )
        .await
        .unwrap_or_else(|e| panic!("grant {n}: {e:?}"));
    }
}
