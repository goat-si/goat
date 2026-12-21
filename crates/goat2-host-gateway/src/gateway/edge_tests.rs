//! Hub-side edge acknowledgement mapping (B-02 Stage 1).

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine as _;
use goat2_contracts::public_webhook::{
    PublicWebhookDelivery, WebhookEdgeAck, is_valid_public_webhook_token,
};
use goat2_contracts::{WebhookIngressDecision, WebhookIngressVerdict};

use super::*;
use crate::gateway::store::GatewayStore;
use crate::gateway::webhooks::{WebhookEndpoint, WebhookSecret, compute_github_signature};

fn decision(verdict: WebhookIngressVerdict) -> Result<WebhookIngressDecision, WebhookGatewayError> {
    Ok(WebhookIngressDecision {
        verdict,
        webhook_id: "wh".into(),
        delivery_id: None,
        verified_at_ms: 0,
        retry_after_secs: None,
        reason: String::new(),
    })
}

#[test]
fn tokens_are_whpub_49_chars_and_unique() {
    let a = generate_public_webhook_token();
    let b = generate_public_webhook_token();
    assert!(is_valid_public_webhook_token(&a), "{}", a.len());
    assert_eq!(a.len(), 49);
    assert_ne!(a, b);
}

#[test]
fn verdicts_map_to_acks() {
    use WebhookIngressVerdict as V;
    assert_eq!(edge_ack_for(&decision(V::Accepted)), WebhookEdgeAck::Stored);
    assert_eq!(
        edge_ack_for(&decision(V::RejectedReplay)),
        WebhookEdgeAck::Duplicate
    );
    assert_eq!(
        edge_ack_for(&decision(V::RejectedInvalidSignature)),
        WebhookEdgeAck::Rejected(401)
    );
    assert_eq!(
        edge_ack_for(&decision(V::RejectedPayloadTooLarge)),
        WebhookEdgeAck::Rejected(413)
    );
    assert_eq!(
        edge_ack_for(&decision(V::RejectedRateLimited)),
        WebhookEdgeAck::Rejected(429)
    );
    assert_eq!(
        edge_ack_for(&decision(V::RejectedHold)),
        WebhookEdgeAck::Rejected(503)
    );
    assert_eq!(edge_error_code(&decision(V::RejectedHold)), Some("held"));
    assert_eq!(
        edge_ack_for(&Err(WebhookGatewayError::UnknownEndpoint)),
        WebhookEdgeAck::Rejected(404)
    );
    assert_eq!(
        edge_ack_for(&Err(WebhookGatewayError::Storage("sqlite_error"))),
        WebhookEdgeAck::Rejected(503)
    );
}

#[test]
fn responses_separate_200_503_and_504() {
    let stored = edge_response(WebhookEdgeAck::Stored, None);
    assert_eq!((stored.status, stored.retry_after_secs), (200, None));
    let full = edge_response(WebhookEdgeAck::Rejected(503), Some("outbox_full"));
    assert_eq!(full.status, 503);
    assert_eq!(full.retry_after_secs, Some(5));
    assert_eq!(full.body["error"], "outbox_full");
    assert_eq!(full.body["retryable"], true);
    let offline = edge_response(WebhookEdgeAck::HubOffline, Some("migrating"));
    assert_eq!((offline.status, offline.retry_after_secs), (503, Some(5)));
    assert_eq!(offline.body["error"], "migrating");
    let timeout = edge_response(WebhookEdgeAck::HubStoreTimeout, None);
    assert_eq!(timeout.status, 504);
    assert_eq!(timeout.retry_after_secs, None);
    assert_eq!(
        timeout.body,
        serde_json::json!({"error": "hub_store_timeout", "retryable": true})
    );
    let dup = edge_response(WebhookEdgeAck::Duplicate, None);
    assert_eq!(dup.status, 409);
    let bad = edge_response(WebhookEdgeAck::Rejected(401), None);
    assert_eq!(bad.body["retryable"], false);
}

fn gateway(dir: &std::path::Path, secret: &WebhookSecret) -> WebhookIngressGateway {
    let store = Arc::new(GatewayStore::open(dir.join("g.sqlite")).unwrap());
    let gw = WebhookIngressGateway::with_store(Arc::new(|| 1_764_624_000_000), store).unwrap();
    gw.register_endpoint(WebhookEndpoint::github("wh-edge", secret.clone()))
        .unwrap();
    gw
}

fn framed(
    secret: &WebhookSecret,
    epoch: u64,
    extra: Option<(&str, &str)>,
) -> PublicWebhookDelivery {
    let body = br#"{"ok":true}"#;
    let mut headers = BTreeMap::new();
    headers.insert(
        "x-hub-signature-256".to_owned(),
        compute_github_signature(secret, body),
    );
    headers.insert("x-github-delivery".to_owned(), "edge-1".to_owned());
    if let Some((k, v)) = extra {
        headers.insert(k.to_owned(), v.to_owned());
    }
    PublicWebhookDelivery {
        webhook_id: "wh-edge".into(),
        hub_epoch: epoch,
        url_secret: None,
        headers,
        path: "/v1/hooks/whpub_x".into(),
        query: String::new(),
        body_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body),
        peer_ip: "203.0.113.9".into(),
        received_at_ms: 1_764_624_000_000,
    }
}

#[test]
fn framed_delivery_is_stored_then_duplicate_and_fenced_by_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let secret = WebhookSecret::new(b"edge".to_vec()).unwrap();
    let gw = gateway(dir.path(), &secret);
    assert_eq!(
        handle_edge_delivery(&gw, &framed(&secret, 4, None), 5),
        (WebhookEdgeAck::HubOffline, Some("hub_epoch_mismatch"))
    );
    assert_eq!(
        handle_edge_delivery(&gw, &framed(&secret, 5, None), 5).0,
        WebhookEdgeAck::Stored
    );
    assert_eq!(
        handle_edge_delivery(&gw, &framed(&secret, 5, None), 5).0,
        WebhookEdgeAck::Duplicate
    );
    assert_eq!(
        handle_edge_delivery(
            &gw,
            &framed(&secret, 5, Some(("X-Goat-Internal-Path", "/x"))),
            5
        )
        .0,
        WebhookEdgeAck::Rejected(400)
    );
    let mut bad_body = framed(&secret, 5, None);
    bad_body.body_b64 = "***".into();
    assert_eq!(
        handle_edge_delivery(&gw, &bad_body, 5).0,
        WebhookEdgeAck::Rejected(400)
    );
    let mut unknown = framed(&secret, 5, None);
    unknown.webhook_id = "wh-missing".into();
    assert_eq!(
        handle_edge_delivery(&gw, &unknown, 5).0,
        WebhookEdgeAck::Rejected(404)
    );
    let mut with_url_secret = framed(&secret, 5, None);
    with_url_secret.url_secret = Some("abcdefghijklmnop".into());
    assert_eq!(
        handle_edge_delivery(&gw, &with_url_secret, 5).0,
        WebhookEdgeAck::Rejected(404)
    );
}
