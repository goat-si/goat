//! Hub side of the public webhook edge (Backlog B-02, Stage 1): what a delivery the Pen relay framed
//! ([`PublicWebhookDelivery`]) becomes on this Hub, and the [`WebhookEdgeAck`] and HTTP answer for it.
//!
//! The edge waits only for the durable SQLite commit [`WebhookIngressGateway::verify_delivery`] makes (the
//! outbox insert and replay claim in one transaction), never for the bot work a delivery triggers. HMAC secrets
//! never leave this Hub: the relay forwards the raw request and gets back only the acknowledgement.

use std::collections::BTreeMap;

use base64::Engine as _;
use goat2_contracts::public_webhook::{
    PUBLIC_WEBHOOK_RETRY_AFTER_SECS, PUBLIC_WEBHOOK_TOKEN_PREFIX,
    PUBLIC_WEBHOOK_TOKEN_RANDOM_BYTES, PublicWebhookDelivery, WebhookEdgeAck,
};
use goat2_contracts::{WebhookIngressDecision, WebhookIngressVerdict};
use rand::RngCore;
use serde_json::{Value, json};

use super::store::MAY_HAVE_RUN;
use super::store::relay_seen::{CLOCK_SKEW_MS, MAX_KEPT_MS, Passage};
use super::webhooks::{
    InboundWebhookRequest, MAX_DELIVERY_ID_LEN, WebhookGatewayError, WebhookIngressGateway,
    has_valid_percent_encoding,
};

/// A fresh opaque public webhook token: `whpub_` + 32 CSPRNG bytes as unpadded base64url (49 characters).
pub fn generate_public_webhook_token() -> String {
    let mut bytes = [0u8; PUBLIC_WEBHOOK_TOKEN_RANDOM_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    format!(
        "{PUBLIC_WEBHOOK_TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

/// The acknowledgement for one verify result: accepted = durably stored; a replay = duplicate; a full outbox,
/// a held endpoint or a store failure = a retryable `503`; an unknown endpoint = `404`.
pub fn edge_ack_for(
    result: &Result<WebhookIngressDecision, WebhookGatewayError>,
) -> WebhookEdgeAck {
    match result {
        Ok(decision) => match decision.verdict {
            WebhookIngressVerdict::Accepted => WebhookEdgeAck::Stored,
            WebhookIngressVerdict::RejectedReplay => WebhookEdgeAck::Duplicate,
            verdict => {
                WebhookEdgeAck::Rejected(WebhookIngressGateway::http_status_for_verdict(verdict))
            }
        },
        Err(err) => WebhookEdgeAck::Rejected(WebhookIngressGateway::http_status_for_error(err)),
    }
}

/// The HTTP answer for an acknowledgement: status, a small JSON body (never echoing request data), and the
/// `Retry-After` seconds for a retryable `503`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeResponse {
    pub status: u16,
    pub body: Value,
    pub retry_after_secs: Option<u32>,
}

/// Build the [`EdgeResponse`] for `ack`. `error_code` overrides the error name of a `503` when the caller knows the
/// specific cause (`outbox_full`, `migrating`, `hub_webhook_pinned_offline`).
pub fn edge_response(ack: WebhookEdgeAck, error_code: Option<&'static str>) -> EdgeResponse {
    let status = ack.http_status();
    let retryable = ack.retryable();
    let (body, retry_after_secs) = match ack {
        WebhookEdgeAck::Stored => (json!({"stored": true}), None),
        WebhookEdgeAck::Duplicate => (
            json!({"error": "duplicate_delivery", "retryable": false}),
            None,
        ),
        WebhookEdgeAck::HubStoreTimeout => (
            json!({"error": "hub_store_timeout", "retryable": true}),
            None,
        ),
        WebhookEdgeAck::HubOffline => (
            json!({"error": error_code.unwrap_or("hub_offline"), "retryable": true}),
            Some(PUBLIC_WEBHOOK_RETRY_AFTER_SECS),
        ),
        WebhookEdgeAck::Rejected(503) => (
            json!({"error": error_code.unwrap_or("hub_unavailable"), "retryable": true}),
            Some(PUBLIC_WEBHOOK_RETRY_AFTER_SECS),
        ),
        WebhookEdgeAck::Rejected(429) => {
            (json!({"error": "rate_limited", "retryable": true}), None)
        }
        WebhookEdgeAck::Rejected(code) => (
            json!({"error": rejected_name(code), "retryable": retryable}),
            None,
        ),
    };
    EdgeResponse {
        status,
        body,
        retry_after_secs,
    }
}

fn rejected_name(code: u16) -> &'static str {
    match code {
        400 => "bad_request",
        401 => "unauthorized",
        404 => "not_found",
        409 => "duplicate_delivery",
        413 => "payload_too_large",
        _ => "rejected",
    }
}

/// The `503` error name for a verify error, when there is a more specific one than `hub_unavailable`.
pub fn edge_error_code(
    result: &Result<WebhookIngressDecision, WebhookGatewayError>,
) -> Option<&'static str> {
    match result {
        Err(WebhookGatewayError::Storage("outbox_full")) => Some("outbox_full"),
        Err(WebhookGatewayError::Storage("webhook_migrating")) => Some("migrating"),
        Err(WebhookGatewayError::Storage(MAY_HAVE_RUN)) => Some(MAY_HAVE_RUN),
        Ok(d) if d.verdict == WebhookIngressVerdict::RejectedHold => Some("held"),
        _ => None,
    }
}

/// Header names a caller may never send: the gateway's own internal headers.
pub fn is_internal_header(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("x-goat-internal-")
}

/// Store a delivery its sender waits for, at the epoch of the route this Hub holds. A webhook without a public route here is a
/// 404: a stale binding at a relay reaches nothing.
pub fn handle_relay_delivery(
    gateway: &WebhookIngressGateway,
    store: &super::store::GatewayStore,
    delivery: &PublicWebhookDelivery,
) -> (WebhookEdgeAck, Option<&'static str>) {
    from_relay(gateway, store, delivery, Passage::Live)
}

/// Store a delivery the relay kept while this Hub was offline. The relay sends it again under the same id until it has
/// an answer, and it counts once. A signature is checked against the time the relay received it, 72 hours ago at most.
///
/// A 503 with the code may_have_run is the last word on a delivery without being an answer about it: this Hub can not
/// tell whether it ran, and did not run it now. The relay must neither send it again nor treat it as settled.
pub fn handle_kept_delivery(
    gateway: &WebhookIngressGateway,
    store: &super::store::GatewayStore,
    delivery: &PublicWebhookDelivery,
    relay_delivery_id: &str,
    now_ms: u64,
) -> (WebhookEdgeAck, Option<&'static str>) {
    let arrived_at_ms = delivery.received_at_ms;
    let valid_id = (1..=MAX_DELIVERY_ID_LEN).contains(&relay_delivery_id.len())
        && relay_delivery_id.bytes().all(|b| b.is_ascii_graphic());
    if !valid_id
        || now_ms.saturating_sub(arrived_at_ms) > MAX_KEPT_MS + CLOCK_SKEW_MS
        || arrived_at_ms > now_ms + CLOCK_SKEW_MS
    {
        return (WebhookEdgeAck::Rejected(400), None);
    }
    let passage = Passage::Kept {
        id: relay_delivery_id,
        arrived_at_ms,
    };
    from_relay(gateway, store, delivery, passage)
}

fn from_relay(
    gateway: &WebhookIngressGateway,
    store: &super::store::GatewayStore,
    delivery: &PublicWebhookDelivery,
    passage: Passage<'_>,
) -> (WebhookEdgeAck, Option<&'static str>) {
    match store.public_route(&delivery.webhook_id) {
        Ok(Some(route)) => {
            // Another gateway over the same store may have changed the endpoint since.
            if gateway
                .sync_endpoint_from_store(&delivery.webhook_id)
                .is_err()
            {
                return (WebhookEdgeAck::Rejected(503), None);
            }
            store_delivery(gateway, delivery, route.hub_epoch, passage)
        }
        Ok(None) => (WebhookEdgeAck::Rejected(404), None),
        Err(_) => (WebhookEdgeAck::Rejected(503), None),
    }
}

/// Verify and durably store one delivery the relay edge framed, as this Hub at `current_epoch`. A delivery
/// framed for another epoch is answered [`WebhookEdgeAck::HubOffline`] (the relay retries against the Hub it
/// now holds). Header hygiene is re-checked here: an internal header or a malformed body is a `400`.
pub fn handle_edge_delivery(
    gateway: &WebhookIngressGateway,
    delivery: &PublicWebhookDelivery,
    current_epoch: u64,
) -> (WebhookEdgeAck, Option<&'static str>) {
    store_delivery(gateway, delivery, current_epoch, Passage::Live)
}

fn store_delivery(
    gateway: &WebhookIngressGateway,
    delivery: &PublicWebhookDelivery,
    current_epoch: u64,
    passage: Passage<'_>,
) -> (WebhookEdgeAck, Option<&'static str>) {
    if delivery.hub_epoch != current_epoch {
        return (WebhookEdgeAck::HubOffline, Some("hub_epoch_mismatch"));
    }
    if !has_valid_percent_encoding(&delivery.path) || !has_valid_percent_encoding(&delivery.query) {
        return (WebhookEdgeAck::Rejected(400), None);
    }
    let Ok(body) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&delivery.body_b64)
    else {
        return (WebhookEdgeAck::Rejected(400), None);
    };
    let mut headers = BTreeMap::new();
    for (name, value) in &delivery.headers {
        let lower = name.to_ascii_lowercase();
        if is_internal_header(&lower) || !value.is_ascii() || headers.contains_key(&lower) {
            return (WebhookEdgeAck::Rejected(400), None);
        }
        headers.insert(lower, value.clone());
    }
    // Recorded under the Hub's own route: neither the public token nor a URL secret reaches the outbox.
    headers.insert(
        "x-goat-internal-path".into(),
        format!("/v1/hooks/{}", delivery.webhook_id),
    );
    if let Some(url_secret) = &delivery.url_secret {
        headers.insert("x-goat-internal-path-secret".into(), url_secret.clone());
    }
    headers.insert("x-goat-internal-query".into(), delivery.query.clone());
    let mut request = InboundWebhookRequest::new(delivery.webhook_id.clone(), headers, body);
    request.source_ip = Some(delivery.peer_ip.clone());
    request.refuse_undeclared_url_secret = true;
    let result = gateway
        .receive_from(&request, passage)
        .map(|receipt| receipt.decision);
    (edge_ack_for(&result), edge_error_code(&result))
}

#[cfg(test)]
#[path = "edge_kept_tests.rs"]
mod kept_tests;
#[cfg(test)]
#[path = "edge_tests.rs"]
mod tests;
