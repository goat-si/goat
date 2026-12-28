//! What is kept of a refused request: enough to see why a sender fails, nothing that could be used to send as it.

use super::*;
use crate::gateway::store::{MAY_HAVE_RUN, WebhookIngressRejection};

/// Headers whose value is kept. Every other value is replaced: a proxy may put the address, and with it a URL token,
/// into a header of any name.
const KEPT_VALUES: &[&str] = &[
    "accept",
    "content-encoding",
    "content-length",
    "content-type",
    "date",
    "linear-delivery",
    "linear-event",
    "linear-timestamp",
    "svix-id",
    "svix-timestamp",
    "transfer-encoding",
    "user-agent",
    "webhook-id",
    "webhook-timestamp",
    "x-github-delivery",
    "x-github-event",
    "x-gitlab-event",
    "x-gitlab-event-uuid",
    "x-slack-request-timestamp",
    "x-slack-retry-num",
    "x-slack-retry-reason",
    "x-webhook-timestamp",
];
const MAX_HEADERS: usize = 64;
const MAX_TEXT_CHARS: usize = 200;

/// A refusal decided before the delivery reached verification.
pub(in crate::gateway) struct EarlyRefusal<'a> {
    pub webhook_id: &'a str,
    pub http_status: u16,
    pub method: &'static str,
    pub headers: BTreeMap<String, String>,
    pub body_bytes: u64,
    pub reason: &'static str,
}

pub(super) const fn verdict_name(verdict: WebhookIngressVerdict) -> &'static str {
    match verdict {
        WebhookIngressVerdict::Accepted => "accepted",
        WebhookIngressVerdict::RejectedHold => "rejected_hold",
        WebhookIngressVerdict::RejectedRateLimited => "rejected_rate_limited",
        WebhookIngressVerdict::RejectedPayloadTooLarge => "rejected_payload_too_large",
        WebhookIngressVerdict::RejectedTimestampOutOfWindow => "rejected_timestamp_out_of_window",
        WebhookIngressVerdict::RejectedMissingSignature => "rejected_missing_signature",
        WebhookIngressVerdict::RejectedInvalidSignature => "rejected_invalid_signature",
        WebhookIngressVerdict::RejectedReplay => "rejected_replay",
    }
}

impl WebhookIngressGateway {
    /// Keep a delivery that was refused. The caller holds no lock of this gateway.
    pub(super) fn audit_refusal(
        &self,
        req: &InboundWebhookRequest,
        method: &'static str,
        result: &Result<WebhookIngressDecision, WebhookGatewayError>,
    ) {
        let (status, verdict, reason) = match result {
            Ok(decision) if decision.verdict == WebhookIngressVerdict::Accepted => return,
            Ok(decision) => (
                Self::http_status_for_verdict(decision.verdict),
                verdict_name(decision.verdict),
                decision.reason.clone(),
            ),
            // Only a registered webhook is kept, so here the address exists and the token in it does not fit.
            Err(WebhookGatewayError::UnknownEndpoint) => (
                404,
                "rejected_token",
                "the token of this address is missing or wrong".to_owned(),
            ),
            Err(err @ WebhookGatewayError::Storage(MAY_HAVE_RUN)) => (
                Self::http_status_for_error(err),
                MAY_HAVE_RUN,
                "a delivery kept while this machine was offline may have run already, so it did not run now: \
                 send it again from its sender if it is missing"
                    .to_owned(),
            ),
            Err(err) => (
                Self::http_status_for_error(err),
                "gateway_error",
                err.to_string(),
            ),
        };
        self.keep_rejection(
            &req.webhook_id,
            (status, verdict, reason),
            method,
            &req.headers,
            req.body.len() as u64,
        );
    }

    /// Keep a request an ingress route refused before it could be verified.
    pub(in crate::gateway) fn audit_early_refusal(&self, refusal: &EarlyRefusal<'_>) {
        self.refresh_for_lookup(refusal.webhook_id);
        let verdict = match refusal.http_status {
            413 => "rejected_payload_too_large",
            _ => "rejected_malformed_request",
        };
        self.keep_rejection(
            refusal.webhook_id,
            (refusal.http_status, verdict, refusal.reason.to_owned()),
            refusal.method,
            &refusal.headers,
            refusal.body_bytes,
        );
    }

    fn keep_rejection(
        &self,
        webhook_id: &str,
        (http_status, verdict, reason): (u16, &'static str, String),
        method: &'static str,
        headers: &BTreeMap<String, String>,
        body_bytes: u64,
    ) {
        let Some(store) = &self.store else { return };
        let signature_header = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let Some(entry) = state.endpoints.get(webhook_id) else {
                return;
            };
            entry.endpoint.config.signature_header.to_ascii_lowercase()
        };
        let now_ms = (self.clock)();
        if !self.limits.may_write_rejection(webhook_id, now_ms) {
            return;
        }
        // Redaction knows a secret while a copy is in memory, and the verify token is read only when it is needed.
        let _verify_token = match store.get_challenge_token(webhook_id) {
            Ok(token) => token,
            Err(err) => {
                tracing::warn!(kind = err.kind(), "refused webhook request not recorded");
                return;
            }
        };
        let redacted_headers = self.redact_headers(headers, &signature_header);
        let rejection = WebhookIngressRejection {
            id: 0,
            webhook_id: webhook_id.to_owned(),
            received_at_ms: now_ms,
            http_status,
            verdict: verdict.to_owned(),
            method: method.to_owned(),
            content_type: redacted_headers.get("content-type").cloned(),
            body_bytes,
            redacted_headers,
            reason,
        };
        // The answer to the sender does not depend on it.
        if let Err(err) = store.record_ingress_rejection(&rejection) {
            tracing::warn!(kind = err.kind(), "refused webhook request not recorded");
        }
    }

    fn redact_headers(
        &self,
        headers: &BTreeMap<String, String>,
        signature_header: &str,
    ) -> BTreeMap<String, String> {
        headers
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .filter(|(name, _)| {
                !name.starts_with("x-goat-internal-") && name.len() <= MAX_TEXT_CHARS
            })
            .take(MAX_HEADERS)
            .map(|(name, value)| {
                let kept = KEPT_VALUES.contains(&name.as_str()) && name != signature_header;
                let value = if kept {
                    self.redact_text(value)
                        .chars()
                        .take(MAX_TEXT_CHARS)
                        .collect()
                } else {
                    REDACTED_WEBHOOK_CREDENTIAL.to_owned()
                };
                (name, value)
            })
            .collect()
    }
}
