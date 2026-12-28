//! The fail-closed delivery pipeline: who sent it (verifiers.rs), whether it may run, and its durable commit.

use super::rate_limits::secs_until;
use super::request_parts::{DeliveryIdParse, resolve_delivery_id};
use super::verifiers::{Attempt, Proof, Refusal};
use super::*;
use crate::gateway::store::relay_seen::{RelayPassage, RelaySeen};

/// What the gateway made of one delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookIngressReceipt {
    pub decision: WebhookIngressDecision,
    /// Which secret proved the sender. None for a delivery refused before that.
    pub matched_secret: Option<MatchedSecret>,
    /// Send this as the answer: the delivery was the sender's address check, and nothing was stored for it.
    pub challenge: Option<ChallengeReply>,
}

impl WebhookIngressGateway {
    fn scrub_delivery_id(&self, delivery_id: Option<String>) -> Option<String> {
        let id = delivery_id?;
        let _publication = self.approval_values.publication();
        let dynamic = self.approval_values.redact(&id);
        let static_redacted = redact_text(&dynamic);
        Some(self.approval_values.redact(&static_redacted))
    }

    /// The decision of [Self::receive] alone. A sender's address check is accepted here without its answer, so a route
    /// that serves such senders calls receive and sends the challenge.
    pub fn verify_delivery(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        self.receive(req).map(|receipt| receipt.decision)
    }

    /// Verify one inbound webhook delivery following the strict fail-closed pipeline:
    /// HMAC verification always precedes `held` and per-endpoint authenticated rate limiting,
    /// and per-source-IP unauthenticated failure tracking never blocks validly signed deliveries.
    /// A refusal is kept for the owner ([GatewayStore::list_ingress_rejections]).
    pub fn receive(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressReceipt, WebhookGatewayError> {
        self.receive_from(req, None)
    }

    /// [Self::receive] for a delivery a relay brought, now or after it kept it for a while. A kept one is stored once
    /// however often it comes, and under the time the relay received it. Everything else goes by the time now: secrets,
    /// hold, rate limit and how long it is remembered.
    pub(in crate::gateway) fn receive_from(
        &self,
        req: &InboundWebhookRequest,
        relay: Option<RelayPassage<'_>>,
    ) -> Result<WebhookIngressReceipt, WebhookGatewayError> {
        let result = {
            let _endpoint_guard = self.endpoint_guard(&req.webhook_id);
            self.receive_guarded(req, relay)
        };
        self.drop_expired_secret(&req.webhook_id);
        let decision = result.as_ref().map(|receipt| receipt.decision.clone());
        self.audit_refusal(req, "POST", &decision.map_err(Clone::clone));
        result
    }

    /// Remove the previous secret of a rotation whose grace is over. It already proves nothing.
    fn drop_expired_secret(&self, webhook_id: &str) {
        let Some(store) = &self.store else { return };
        let now_ms = (self.clock)();
        let over = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let entry = state.endpoints.get(webhook_id);
            entry.is_some_and(|entry| entry.endpoint.grace_is_over(now_ms))
        };
        if over && let Err(err) = store.clear_expired_grace(now_ms) {
            tracing::warn!(kind = err.kind(), "expired webhook secret not removed");
        }
    }

    fn receive_guarded(
        &self,
        req: &InboundWebhookRequest,
        relay: Option<RelayPassage<'_>>,
    ) -> Result<WebhookIngressReceipt, WebhookGatewayError> {
        // The store is authoritative: an endpoint another gateway over the same store registered (or an Auto-Hub
        // transfer activated) is loaded on first use, and one the store no longer has (retired by a transfer) is
        // dropped from the cache and answers 404, instead of either waiting for a restart.
        let _secrets = self.store.as_ref().map(|store| store.use_secrets());
        if self.store.is_some() {
            self.refresh_endpoint_from_store_locked(&req.webhook_id)?;
        }
        let mut receipt = self.verify_delivery_locked(req, relay)?;
        // Scrub echoed `delivery_id` AFTER releasing `self.state` so `self.state` and
        // `self.approval_values` locks are never held simultaneously.
        receipt.decision.delivery_id = self.scrub_delivery_id(receipt.decision.delivery_id);
        Ok(receipt)
    }

    /// Count a failed sender against its address. Some: the seconds it has to wait.
    pub(super) fn record_unauth_failure(
        &self,
        req: &InboundWebhookRequest,
        now_ms: u64,
    ) -> Option<u32> {
        let ip = req.source_ip.as_deref().map(str::trim)?;
        if ip.is_empty() {
            return None;
        }
        let limit = self.unauth_ip_limit_per_minute as usize;
        self.limits.record_unauth_failure(ip, limit, now_ms)
    }

    fn verify_delivery_locked(
        &self,
        req: &InboundWebhookRequest,
        relay: Option<RelayPassage<'_>>,
    ) -> Result<WebhookIngressReceipt, WebhookGatewayError> {
        let now_ms = (self.clock)();
        let arrived_at_ms = match relay {
            Some(RelayPassage::Kept { arrived_at_ms, .. }) => arrived_at_ms,
            Some(RelayPassage::Live) | None => now_ms,
        };
        let times = Times {
            now_ms,
            arrived_at_ms,
        };
        let decide = |verdict, delivery_id, retry_after_secs, reason| {
            Ok(WebhookIngressReceipt {
                decision: build_decision(
                    verdict,
                    &req.webhook_id,
                    delivery_id,
                    now_ms,
                    retry_after_secs,
                    reason,
                ),
                matched_secret: None,
                challenge: None,
            })
        };

        // 1. Endpoint lookup. The endpoint guard keeps this copy current until the delivery is decided.
        let sent_url_secret = req.internal_header("x-goat-internal-path-secret");
        let endpoint = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let entry = state.endpoints.get(&req.webhook_id);
            entry.map(|entry| entry.endpoint.clone())
        };
        let Some(endpoint) = endpoint else {
            url_secret::compare_with_unknown(sent_url_secret);
            return Err(WebhookGatewayError::UnknownEndpoint);
        };

        // 1b. The declared URL secret comes before every other answer, which would otherwise show the endpoint exists.
        let url_secret_ok = match &endpoint.url_secret {
            Some(declared) => declared.matches(sent_url_secret),
            None => {
                url_secret::compare_with_unknown(sent_url_secret);
                sent_url_secret.is_none()
                    || endpoint.scheme == WebhookAuthScheme::BearerOrPathSecret
                    || !req.refuse_undeclared_url_secret
            }
        };
        if !url_secret_ok {
            self.record_unauth_failure(req, now_ms);
            return Err(WebhookGatewayError::UnknownEndpoint);
        }

        // 2. Hard payload & delivery_id bounds (before HMAC, independent of `held`).
        let parsed_delivery_id = resolve_delivery_id(req, &endpoint);
        if req.body.len() > endpoint.config.max_payload_bytes as usize {
            let delivery_id = match parsed_delivery_id {
                DeliveryIdParse::Valid(id) => id,
                DeliveryIdParse::Invalid => None,
            };
            return decide(
                WebhookIngressVerdict::RejectedPayloadTooLarge,
                delivery_id,
                None,
                "webhook payload exceeds configured size limit",
            );
        }
        let DeliveryIdParse::Valid(delivery_id) = parsed_delivery_id else {
            return decide(
                WebhookIngressVerdict::RejectedPayloadTooLarge,
                None,
                None,
                "webhook delivery_id exceeds maximum length or contains disallowed characters",
            );
        };

        // 3-5. Authenticate before revealing hold state or consuming authenticated rate budget.
        let attempt = Attempt {
            req,
            endpoint: &endpoint,
            now_ms,
            arrived_at_ms,
            evaluations: &self.hmac_evaluations,
        };
        let proof = match attempt.authenticate() {
            Ok(proof) => proof,
            Err(Refusal::Unknown) => {
                self.record_unauth_failure(req, now_ms);
                return Err(WebhookGatewayError::UnknownEndpoint);
            }
            Err(Refusal::Answered(verdict, reason)) => {
                return match self.record_unauth_failure(req, now_ms) {
                    Some(retry_secs) => decide(
                        WebhookIngressVerdict::RejectedRateLimited,
                        delivery_id,
                        Some(retry_secs),
                        "unauthenticated source rate limit exceeded",
                    ),
                    None => decide(verdict, delivery_id, None, reason),
                };
            }
        };

        // === Authenticated caller proven below this line ===
        let delivery_id = proof.delivery_id.clone().or(delivery_id);
        let challenge = if endpoint.scheme == WebhookAuthScheme::Slack && endpoint.sender.is_none()
        {
            challenge::slack_url_verification(req)
        } else {
            None
        };
        let mut receipt = if challenge.is_some() {
            decide(
                WebhookIngressVerdict::Accepted,
                delivery_id,
                None,
                "webhook address check answered",
            )?
        } else {
            let (verdict, retry_secs, reason) =
                self.admit(req, &endpoint, &proof, delivery_id.as_deref(), times, relay)?;
            decide(verdict, delivery_id, retry_secs, reason)?
        };
        receipt.matched_secret = Some(proof.matched);
        receipt.challenge = challenge;
        Ok(receipt)
    }

    /// Steps 6 to 8 for a proven sender: hold, replay and rate limit, then the durable commit.
    fn admit(
        &self,
        req: &InboundWebhookRequest,
        endpoint: &WebhookEndpoint,
        proof: &Proof,
        delivery_id: Option<&str>,
        times: Times,
        relay: Option<RelayPassage<'_>>,
    ) -> Result<(WebhookIngressVerdict, Option<u32>, &'static str), WebhookGatewayError> {
        const REPLAY: (WebhookIngressVerdict, Option<u32>, &str) = (
            WebhookIngressVerdict::RejectedReplay,
            None,
            "webhook delivery was already accepted within replay window",
        );
        let Times {
            now_ms,
            arrived_at_ms,
        } = times;
        // 6. Post-HMAC Hold Rejection (never leaks hold state to unauthenticated callers, and
        //    never consumes authenticated rate budget or poisons the replay cache).
        if endpoint.config.held {
            return Ok((
                WebhookIngressVerdict::RejectedHold,
                None,
                "webhook endpoint is currently held",
            ));
        }

        // 7. Post-HMAC replay deduplication cache (ONLY after HMAC succeeds and endpoint is active).
        //    Always key replay on the cryptographically signed material (plus `delivery_id` as an
        //    additional key when present) so changing or stripping an unsigned `delivery_id` or
        //    unsigned timestamp header can never bypass replay protection or poison future IDs.
        //    Entries outlive the replay window by the accepted future skew, so a delivery with a future-skewed
        //    timestamp never outlives its entry.
        let (signed_secs, delivery_secs) = endpoint.replay_retention_secs();
        // The clock of a relay may be ahead of this one.
        let from_ms = now_ms.max(arrived_at_ms);
        let expiry = |secs: u64| from_ms.saturating_add(secs.saturating_mul(1000));
        let keys: Vec<(String, u64)> = (proof.replay_keys.iter())
            .map(|key| (key.clone(), expiry(signed_secs)))
            .chain(delivery_id.map(|id| (format!("id:{id}"), expiry(delivery_secs))))
            .collect();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let Some(entry) = state.endpoints.get_mut(&req.webhook_id) else {
                return Err(WebhookGatewayError::UnknownEndpoint);
            };
            entry.prune_replay_cache(now_ms);
            if keys
                .iter()
                .any(|(key, _)| entry.replay_cache.contains_key(key))
            {
                return Ok(REPLAY);
            }
        }

        // 8. Post-HMAC per-endpoint authenticated sliding 60-second rate limit. The place is given back when the
        //    delivery is not stored.
        let rate_limit = endpoint.config.rate_limit_per_minute as usize;
        let slot = match self.limits.reserve(&req.webhook_id, rate_limit, now_ms) {
            Ok(slot) => slot,
            Err(retry_secs) => {
                return Ok((
                    WebhookIngressVerdict::RejectedRateLimited,
                    Some(retry_secs),
                    "webhook rate limit exceeded",
                ));
            }
        };
        // Fail closed rather than silently evicting live unexpired replay entries when full.
        let full_until_ms = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let entry = state.endpoints.get(&req.webhook_id);
            entry
                .filter(|entry| !entry.has_replay_capacity(keys.len()))
                .map(|entry| entry.earliest_live_replay_expiry_ms().unwrap_or(now_ms))
        };
        if let Some(full_until_ms) = full_until_ms {
            return Ok((
                WebhookIngressVerdict::RejectedRateLimited,
                Some(secs_until(full_until_ms, now_ms)),
                "webhook replay cache capacity reached",
            ));
        }

        let seen = relay.map(|passage| {
            let signed_time =
                !proof.replay_keys.is_empty() && signed_secs < GITHUB_REPLAY_RETENTION_SECS;
            let id_until_ms = arrived_at_ms.saturating_add(delivery_secs.saturating_mul(1000));
            RelaySeen {
                passage,
                keys: (keys.iter().enumerate())
                    .map(|(n, (key, _))| {
                        // The same signed content is the same delivery. An id may come back for another one.
                        let signed = n < proof.replay_keys.len();
                        (
                            key.clone(),
                            if signed { i64::MAX as u64 } else { id_until_ms },
                        )
                    })
                    .collect(),
                signed_window_ms: signed_time.then(|| signed_secs.saturating_mul(1000)),
            }
        });
        if let Some(store) = &self.store
            && !store
                .enqueue_webhook_with_replay_expirations(
                    &outbox_row(
                        req,
                        endpoint,
                        keys.first().filter(|_| !proof.replay_keys.is_empty()),
                        arrived_at_ms,
                    ),
                    &keys,
                    now_ms,
                    endpoint.is_signed(),
                    seen.as_ref(),
                )
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?
        {
            return Ok(REPLAY);
        }
        slot.keep();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // The endpoint guard keeps the endpoint registered while the lock was released for the
        // store write; fail closed like the lookup at the top if that ever stops holding.
        let Some(entry) = state.endpoints.get_mut(&req.webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };
        for (key, expires_at_ms) in keys {
            entry.record_replay_key(key, expires_at_ms);
        }
        let reason = match proof.matched {
            MatchedSecret::Current => "webhook delivery verified",
            MatchedSecret::Previous => "webhook delivery verified with the previous secret",
        };
        Ok((WebhookIngressVerdict::Accepted, None, reason))
    }
}

#[derive(Clone, Copy)]
struct Times {
    now_ms: u64,
    /// Differs from now for a delivery a relay kept.
    arrived_at_ms: u64,
}

/// The stored form of a delivery. Its id follows from the signed content, when there is any.
fn outbox_row(
    req: &InboundWebhookRequest,
    endpoint: &WebhookEndpoint,
    signed_key: Option<&(String, u64)>,
    received_at_ms: u64,
) -> PendingWebhook {
    let delivery_id = match signed_key {
        Some((key, expires_at_ms)) => {
            let mut digest = Sha256::new();
            digest.update((req.webhook_id.len() as u64).to_be_bytes());
            digest.update(req.webhook_id.as_bytes());
            digest.update(key.as_bytes());
            digest.update(expires_at_ms.to_be_bytes());
            format!("whdel-{:x}", digest.finalize())
        }
        None => format!("whdel-{}", uuid::Uuid::new_v4()),
    };
    let internal = |name| req.internal_header(name).unwrap_or_default();
    let mut headers = scrub_webhook_headers(&req.headers, Some(&endpoint.config.signature_header));
    headers.remove("x-goat-event-type");
    if endpoint.scheme == WebhookAuthScheme::StandardWebhooks
        && let Some(event_type) = standard_webhooks_event_type(&req.body)
    {
        headers.insert("x-goat-event-type".to_owned(), event_type);
    }
    PendingWebhook {
        delivery_id,
        webhook_id: req.webhook_id.clone(),
        body: req.body.clone(),
        headers,
        path: internal("x-goat-internal-path").to_owned(),
        query: scrub_webhook_query(internal("x-goat-internal-query")),
        received_at_ms,
    }
}

fn standard_webhooks_event_type(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let event_type = value.as_object()?.get("type")?.as_str()?;
    if (1..=128).contains(&event_type.len())
        && event_type.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        Some(event_type.to_owned())
    } else {
        None
    }
}

fn build_decision(
    verdict: WebhookIngressVerdict,
    webhook_id: &str,
    delivery_id: Option<String>,
    verified_at_ms: u64,
    retry_after_secs: Option<u32>,
    reason: &'static str,
) -> WebhookIngressDecision {
    WebhookIngressDecision {
        verdict,
        webhook_id: webhook_id.to_owned(),
        delivery_id,
        verified_at_ms,
        retry_after_secs,
        reason: reason.to_owned(),
    }
}
