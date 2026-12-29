//! Pen 2 integration & security tests for starting a remote thread with file/image attachments.

use goat2_host_testkit as _;

#[path = "support/attachment_peers.rs"]
pub mod attachment_peers;

use attachment_peers::{
    Node, accepted_inputs, access, attachment_node, attachment_start, connect_start,
    direct_ui_start, draft_image, draft_text, legacy_peer, peer,
};
use goat2_contracts::{ChatAttachment, ClientFrame, ProjectId};
use goat2_host::api::WsHost;
use goat2_host::mcp::remote_dispatch::{
    PeerRpcBody, PeerRpcRequest, UiAttachmentMeta, handle_peer_rpc_with_access,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-remote-start-attachment-png";
const TXT: &[u8] = b"hello remote first turn file";

async fn wired_pair(owner_members: &[&str], clock: Option<Arc<AtomicU64>>) -> (Node, Node) {
    let owner = attachment_node("peer-a", owner_members, clock).await;
    let sender = attachment_node("peer-b", &["peer-a"], None).await;
    connect_start(&sender, &owner);
    (owner, sender)
}

fn start_frame(
    key: &str,
    text: Option<&str>,
    attachments: Vec<ChatAttachment>,
    project_id: Option<ProjectId>,
) -> ClientFrame {
    attachment_start(
        key,
        key,
        "Remote attach start",
        text,
        attachments,
        project_id,
    )
}

#[test]
fn ui_start_wire_omits_attachments_when_none_and_supports_draft_offer_without_thread_id() {
    let without = serde_json::to_value(direct_ui_start("k1", "Direct", "direct", None)).unwrap();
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
    let img = draft_image(&sender.host, "d-img", "shot.png", PNG).await;
    let doc = draft_text(&sender.host, "d-txt", "notes.txt", TXT).await;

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
            .dir
            .path()
            .join("threads")
            .join(tid.as_str())
            .join(rel);
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }

    // #6592: mobile deletes eager drafts from the paired host after a successful remote start.
    for (idx, local_draft) in [&img, &doc].into_iter().enumerate() {
        let rel = local_draft.blob.as_ref().expect("draft blob").path.as_str();
        let draft_path = sender.dir.path().join("attachment-uploads").join(rel);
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
    let img1 = draft_image(&sender.host, "d-only-1", "a.png", PNG).await;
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

    let img2 = draft_image(&sender.host, "d-only-2", "b.png", PNG).await;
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
    let sender = attachment_node("peer-b", &["peer-a"], None).await;
    let sent_rpc = legacy_peer(
        &sender.host,
        None,
        &[
            "remote_dispatch/1",
            "ui_start_thread/1",
            "ui_thread_control.attachments/1",
        ],
    );

    let img = draft_image(&sender.host, "d-old", "shot.png", PNG).await;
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

    let owner_local = draft_text(&owner.host, "owner-draft", "priv.txt", TXT).await;
    let peer_b = peer("peer-b");
    let peer_c = peer("peer-c");
    let access = access("peer-a", &["peer-b", "peer-c"]);

    let start_as_b = |id: &str, key: &str, draft| {
        let request = direct_ui_start(key, "Direct", "direct", Some(vec![draft]));
        handle_peer_rpc_with_access(
            &owner.host,
            &peer_b,
            PeerRpcRequest::new(id, PeerRpcBody::UiStartThread { request }),
            Some(&access),
        )
    };
    let steal_local = start_as_b("req-local", "steal-local", owner_local).await;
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
    let steal_c = start_as_b("req-steal-c", "steal-c", peer_c_att).await;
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
    let img = draft_image(&sender.host, "d-idem", "shot.png", PNG).await;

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

    let retry = start_frame("retry-key", Some("first"), vec![img.clone()], None);
    let first = sender
        .host
        .command(retry.clone())
        .await
        .expect("first start succeeds");
    let second = sender
        .host
        .command(retry)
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
