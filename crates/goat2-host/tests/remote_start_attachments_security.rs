//! Remote thread start regressions for draft ownership and retryable refusals.

use goat2_host_testkit as _;

#[path = "support/attachment_peers.rs"]
pub mod attachment_peers;

use attachment_peers::{
    Node, Profile, access, attachment_node, attachment_start, connect_start, direct_ui_start,
    draft_text, open_node, peer,
};
use goat2_contracts::ChatAttachment;
use goat2_host::api::WsHost;
use goat2_host::mcp::remote_dispatch::{
    PeerRpcBody, PeerRpcRequest, PeerRpcResponse, handle_peer_rpc_with_access,
};

async fn start_as_peer_b(
    owner: &Node,
    req_id: &str,
    key: &str,
    draft: ChatAttachment,
) -> PeerRpcResponse {
    let peer_b = peer("peer-b");
    let access = access("peer-a", &["peer-b"]);
    let request = direct_ui_start(key, "Adv", "hi", Some(vec![draft]));
    handle_peer_rpc_with_access(
        &owner.host,
        &peer_b,
        PeerRpcRequest::new(req_id, PeerRpcBody::UiStartThread { request }),
        Some(&access),
    )
    .await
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
    let dir = tempfile::tempdir().unwrap();
    let rd = dir.path().join("remote-dispatch");
    std::fs::create_dir_all(&rd).unwrap();
    std::fs::write(rd.join("state.json"), serde_json::to_vec(&seeded).unwrap()).unwrap();
    let owner = open_node(
        dir,
        "peer-a",
        &["peer-b"],
        Profile::Attachments { clock: None },
    )
    .await;
    let before = owner.host.store().cards().len();
    let victim_draft = draft_text(&owner.host, "victim-key", "secret.txt", b"top-secret").await;

    let resp = start_as_peer_b(&owner, "req-toctou", "race-cid", victim_draft).await;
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
    let owner = attachment_node("peer-a", &["peer-b"], None).await;
    let before = owner.host.store().cards().len();

    // A WS/local client crafts a clientRequestId matching peer-b's mesh-start prefix.
    let spoofed_key = format!(
        "{}deadbeef.0",
        goat2_host_ports::mcp::remote_attachments::ui_start_peer_prefix("peer-b")
    );
    let spoofed_draft = draft_text(&owner.host, &spoofed_key, "spoof.txt", b"local-ws-bytes").await;

    let resp = start_as_peer_b(&owner, "req-spoof", "spoof-cid", spoofed_draft).await;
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
    let owner = attachment_node("peer-a", &["peer-b"], None).await;
    let sender = attachment_node("peer-b", &["peer-a"], None).await;
    owner
        .host
        .remote_dispatch()
        .attachment_receiver()
        .set_size_limit_for_tests(16);
    connect_start(&sender, &owner);

    let big = draft_text(&sender.host, "big-draft", "big.txt", &[b'x'; 64]).await;
    let start = |req_id: &str, file| {
        attachment_start(
            req_id,
            "same-cid",
            "Start",
            Some("with big file"),
            vec![file],
            None,
        )
    };
    let err = sender
        .host
        .command(start("same-cid", big.clone()))
        .await
        .expect_err("oversized file must be rejected by owner limit before UiStartThread");
    assert_eq!(err.reason, "payload_too_large");

    // A fresh request with the same idempotency key must retry after the limit changes.
    owner
        .host
        .remote_dispatch()
        .attachment_receiver()
        .set_size_limit_for_tests(1024);
    let ok = sender
        .host
        .command(start("same-cid-2", big))
        .await
        .expect("passing pre-start refusal must allow same-key retry once condition clears");
    assert!(ok.thread_id.is_some());
}
