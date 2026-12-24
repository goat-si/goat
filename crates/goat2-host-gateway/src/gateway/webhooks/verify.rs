//! The fail-closed delivery verification pipeline and its parsing and HMAC helpers.

use super::signing::encode_hex_lower;
use super::*;

impl WebhookIngressGateway {
    fn scrub_delivery_id(&self, delivery_id: Option<String>) -> Option<String> {
        let id = delivery_id?;
        let _publication = self.approval_values.publication();
        let dynamic = self.approval_values.redact(&id);
        let static_redacted = redact_text(&dynamic);
        Some(self.approval_values.redact(&static_redacted))
    }

    /// Verify one inbound webhook delivery following the strict fail-closed pipeline:
    /// HMAC verification always precedes `held` and per-endpoint authenticated rate limiting,
    /// and per-source-IP unauthenticated failure tracking never blocks validly signed deliveries.
    pub fn verify_delivery(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        let _endpoint_guard = self.endpoint_guard(&req.webhook_id);
        // The store is authoritative: an endpoint another gateway over the same store registered (or an Auto-Hub
        // transfer activated) is loaded on first use, and one the store no longer has (retired by a transfer) is
        // dropped from the cache and answers 404, instead of either waiting for a restart.
        if self.store.is_some() {
            self.refresh_endpoint_from_store_locked(&req.webhook_id)?;
        }
        let mut decision = self.verify_delivery_locked(req)?;
        // Scrub echoed `delivery_id` AFTER releasing `self.state` so `self.state` and
        // `self.approval_values` locks are never held simultaneously.
        decision.delivery_id = self.scrub_delivery_id(decision.delivery_id);
        Ok(decision)
    }

    fn verify_delivery_locked(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        let now_ms = (self.clock)();
        let source_ip = req
            .source_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty());

        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // 1. Endpoint lookup.
        let sent_url_secret = match lookup_header_ci(&req.headers, "x-goat-internal-path-secret") {
            HeaderLookup::Single(value) => Some(value),
            HeaderLookup::Missing | HeaderLookup::Duplicate => None,
        };
        let Some(entry) = state.endpoints.get(&req.webhook_id) else {
            url_secret::compare_with_unknown(sent_url_secret);
            return Err(WebhookGatewayError::UnknownEndpoint);
        };
        let scheme = entry.endpoint.scheme;

        // 1b. The declared URL secret comes before every other answer, which would otherwise show the endpoint exists.
        let url_secret_ok = match &entry.endpoint.url_secret {
            Some(declared) => declared.matches(sent_url_secret),
            None => {
                url_secret::compare_with_unknown(sent_url_secret);
                sent_url_secret.is_none()
                    || scheme == WebhookAuthScheme::BearerOrPathSecret
                    || !req.refuse_undeclared_url_secret
            }
        };
        if !url_secret_ok {
            if let Some(ip) = source_ip {
                let _ = state.record_unauth_ip_failure_and_check_limit(ip, now_ms);
            }
            return Err(WebhookGatewayError::UnknownEndpoint);
        }

        // Resolve delivery_id (for GitHub, fall back to X-GitHub-Delivery when delivery_id is None).
        let parsed_delivery_id = resolve_delivery_id(req, scheme);
        let delivery_id_for_echo = match &parsed_delivery_id {
            DeliveryIdParse::Valid(id) => id.clone(),
            DeliveryIdParse::Invalid => None,
        };

        // 2. Hard payload & delivery_id bounds (before HMAC, independent of `held`).
        let max_payload_bytes = state.endpoints[&req.webhook_id]
            .endpoint
            .config
            .max_payload_bytes as usize;
        if req.body.len() > max_payload_bytes {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedPayloadTooLarge,
                &req.webhook_id,
                delivery_id_for_echo,
                now_ms,
                None,
                "webhook payload exceeds configured size limit",
            ));
        }
        let delivery_id_raw = match parsed_delivery_id {
            DeliveryIdParse::Valid(id) => id,
            DeliveryIdParse::Invalid => {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedPayloadTooLarge,
                    &req.webhook_id,
                    None,
                    now_ms,
                    None,
                    "webhook delivery_id exceeds maximum length or contains disallowed characters",
                ));
            }
        };

        // 3-5. Authenticate before revealing hold state or consuming authenticated rate budget.
        let endpoint = state.endpoints[&req.webhook_id].endpoint.clone();
        let signed_key = match scheme {
            WebhookAuthScheme::StandardWebhooks => {
                match self.authenticate_standard_webhooks(
                    &mut state,
                    req,
                    &endpoint,
                    source_ip,
                    delivery_id_raw.as_deref(),
                    now_ms,
                ) {
                    Ok(proof) => Some(signed_replay_key(
                        scheme,
                        Some(&proof.timestamp),
                        &proof.tag,
                        &req.body,
                    )),
                    Err(decision) => return Ok(decision),
                }
            }
            WebhookAuthScheme::BearerOrPathSecret => {
                self.hmac_evaluations.fetch_add(1, Ordering::Relaxed);
                if !verify_bearer_or_path_secret(req, &endpoint.secret) {
                    if let Some(ip) = source_ip {
                        let _ = state.record_unauth_ip_failure_and_check_limit(ip, now_ms);
                    }
                    return Err(WebhookGatewayError::UnknownEndpoint);
                }
                None
            }
            _ => {
                match self.authenticate_configured_hmac(
                    &mut state,
                    req,
                    &endpoint,
                    source_ip,
                    delivery_id_raw.as_deref(),
                    now_ms,
                ) {
                    Ok(proof) => Some(signed_replay_key(
                        scheme,
                        proof.signed_timestamp.as_deref(),
                        &proof.tag,
                        &req.body,
                    )),
                    Err(decision) => return Ok(decision),
                }
            }
        };

        // === Authenticated caller proven below this line ===
        let Some(entry) = state.endpoints.get_mut(&req.webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };

        // 6. Post-HMAC Hold Rejection (never leaks hold state to unauthenticated callers, and
        //    never consumes authenticated rate budget or poisons the replay cache).
        if entry.endpoint.config.held {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedHold,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook endpoint is currently held",
            ));
        }

        // 7. Post-HMAC replay deduplication cache (ONLY after HMAC succeeds and endpoint is active).
        //    Always key replay on the cryptographically signed material (plus `delivery_id` as an
        //    additional key when present) so changing or stripping an unsigned `delivery_id` or
        //    unsigned timestamp header can never bypass replay protection or poison future IDs.
        entry.prune_replay_cache(now_ms);
        if signed_key
            .as_ref()
            .is_some_and(|key| entry.replay_cache.contains_key(key))
        {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
            ));
        }
        let delivery_key = delivery_id_raw.as_deref().map(|id| format!("id:{id}"));
        if let Some(key) = &delivery_key
            && entry.replay_cache.contains_key(key)
        {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
            ));
        }

        // 8. Post-HMAC per-endpoint authenticated sliding 60-second rate limit.
        prune_sliding_window(&mut entry.rate_window, now_ms);
        if entry.rate_window.len() >= entry.endpoint.config.rate_limit_per_minute as usize {
            let oldest_ms = entry.rate_window.front().copied().unwrap_or(now_ms);
            let remaining_ms = oldest_ms
                .saturating_add(RATE_LIMIT_WINDOW_MS)
                .saturating_sub(now_ms);
            let retry_secs = remaining_ms.div_ceil(1000).clamp(1, u64::from(u32::MAX)) as u32;
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedRateLimited,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                Some(retry_secs),
                "webhook rate limit exceeded",
            ));
        }

        // Fail closed rather than silently evicting live unexpired replay entries when full.
        let needed_entries =
            usize::from(signed_key.is_some()) + usize::from(delivery_key.is_some());
        if !entry.has_replay_capacity(needed_entries) {
            let earliest_exp = entry.earliest_live_replay_expiry_ms().unwrap_or(now_ms);
            let retry_secs = earliest_exp
                .saturating_sub(now_ms)
                .div_ceil(1000)
                .clamp(1, u64::from(u32::MAX)) as u32;
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedRateLimited,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                Some(retry_secs),
                "webhook replay cache capacity reached",
            ));
        }

        // Retain replay keys for `replay_window_secs + MAX_FUTURE_SKEW_SECS + 1` so a delivery
        // carrying a future-skewed timestamp can never outlive its replay entry while still
        // passing the timestamp window check. Entries are ordered by expiry, not insertion time.
        // Because `GitHub` webhooks carry no signed timestamp, retain persisted replay keys for
        // at least `GITHUB_REPLAY_RETENTION_SECS` (72 hours).
        let base_retention_secs = u64::from(entry.endpoint.config.replay_window_secs)
            .saturating_add(MAX_FUTURE_SKEW_SECS as u64)
            .saturating_add(1);
        let signed_retention_secs = match scheme {
            WebhookAuthScheme::GitHub | WebhookAuthScheme::BodyHmac => {
                GITHUB_REPLAY_RETENTION_SECS.max(base_retention_secs)
            }
            WebhookAuthScheme::Standard
            | WebhookAuthScheme::Slack
            | WebhookAuthScheme::StandardWebhooks
            | WebhookAuthScheme::BearerOrPathSecret => base_retention_secs,
        };
        let delivery_retention_secs = match scheme {
            WebhookAuthScheme::BodyHmac
            | WebhookAuthScheme::StandardWebhooks
            | WebhookAuthScheme::BearerOrPathSecret => base_retention_secs.max(24 * 3600),
            WebhookAuthScheme::Standard | WebhookAuthScheme::Slack => base_retention_secs,
            WebhookAuthScheme::GitHub => signed_retention_secs,
        };
        let signed_expires_at_ms =
            now_ms.saturating_add(signed_retention_secs.saturating_mul(1000));
        let delivery_expires_at_ms =
            now_ms.saturating_add(delivery_retention_secs.saturating_mul(1000));

        let mut keys_to_persist = Vec::with_capacity(needed_entries);
        if let Some(key) = &signed_key {
            keys_to_persist.push((key.clone(), signed_expires_at_ms));
        }
        if let Some(key) = &delivery_key {
            keys_to_persist.push((key.clone(), delivery_expires_at_ms));
        }
        drop(state);
        if let Some(store) = &self.store {
            let outbox_delivery_id = match &signed_key {
                Some(signed_key) => {
                    let mut digest = Sha256::new();
                    digest.update((req.webhook_id.len() as u64).to_be_bytes());
                    digest.update(req.webhook_id.as_bytes());
                    digest.update(signed_key.as_bytes());
                    digest.update(signed_expires_at_ms.to_be_bytes());
                    format!("whdel-{:x}", digest.finalize())
                }
                None => format!("whdel-{}", uuid::Uuid::new_v4()),
            };
            let raw_path = match lookup_header_ci(&req.headers, "x-goat-internal-path") {
                HeaderLookup::Single(value) => value.to_owned(),
                HeaderLookup::Missing | HeaderLookup::Duplicate => String::new(),
            };
            let raw_query = match lookup_header_ci(&req.headers, "x-goat-internal-query") {
                HeaderLookup::Single(value) => value,
                HeaderLookup::Missing | HeaderLookup::Duplicate => "",
            };
            let mut headers =
                scrub_webhook_headers(&req.headers, Some(&endpoint.config.signature_header));
            headers.remove("x-goat-event-type");
            if scheme == WebhookAuthScheme::StandardWebhooks
                && let Some(event_type) = standard_webhooks_event_type(&req.body)
            {
                headers.insert("x-goat-event-type".to_owned(), event_type);
            }
            let delivery = PendingWebhook {
                delivery_id: outbox_delivery_id,
                webhook_id: req.webhook_id.clone(),
                body: req.body.clone(),
                headers,
                path: raw_path,
                query: scrub_webhook_query(raw_query),
                received_at_ms: now_ms,
            };
            if !store
                .enqueue_webhook_with_replay_expirations(
                    &delivery,
                    &keys_to_persist,
                    now_ms,
                    scheme != WebhookAuthScheme::BearerOrPathSecret,
                )
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?
            {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedReplay,
                    &req.webhook_id,
                    delivery_id_raw,
                    now_ms,
                    None,
                    "webhook delivery was already accepted within replay window",
                ));
            }
        }

        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // The endpoint guard keeps the endpoint registered while the lock was released for the
        // store write; fail closed like the lookup at the top if that ever stops holding.
        let Some(entry) = state.endpoints.get_mut(&req.webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };
        entry.rate_window.push_back(now_ms);
        if let Some(key) = signed_key {
            entry.record_replay_key(key, signed_expires_at_ms);
        }
        if let Some(key) = delivery_key {
            entry.record_replay_key(key, delivery_expires_at_ms);
        }

        Ok(build_decision(
            WebhookIngressVerdict::Accepted,
            &req.webhook_id,
            delivery_id_raw,
            now_ms,
            None,
            "webhook delivery verified",
        ))
    }

    fn authenticate_configured_hmac(
        &self,
        state: &mut GatewayState,
        req: &InboundWebhookRequest,
        endpoint: &WebhookEndpoint,
        source_ip: Option<&str>,
        delivery_id: Option<&str>,
        now_ms: u64,
    ) -> Result<ConfiguredHmacProof, WebhookIngressDecision> {
        let reject =
            |state: &mut GatewayState, verdict: WebhookIngressVerdict, reason: &'static str| {
                unauth_rejection(
                    state,
                    source_ip,
                    &req.webhook_id,
                    delivery_id.map(str::to_owned),
                    now_ms,
                    verdict,
                    reason,
                )
            };
        let cfg = &endpoint.config;
        let sig_raw = match lookup_header_ci(&req.headers, &cfg.signature_header) {
            HeaderLookup::Missing => {
                return Err(reject(
                    state,
                    WebhookIngressVerdict::RejectedMissingSignature,
                    "webhook signature header is missing",
                ));
            }
            HeaderLookup::Duplicate => {
                return Err(reject(
                    state,
                    WebhookIngressVerdict::RejectedInvalidSignature,
                    "webhook signature header is ambiguous",
                ));
            }
            HeaderLookup::Single("") => {
                return Err(reject(
                    state,
                    WebhookIngressVerdict::RejectedMissingSignature,
                    "webhook signature header is empty",
                ));
            }
            HeaderLookup::Single(value) => value,
        };
        let encoded_sig = match cfg.signature_prefix.as_deref() {
            Some(prefix) => match sig_raw.strip_prefix(prefix) {
                Some(rest) => rest,
                None => {
                    return Err(reject(
                        state,
                        WebhookIngressVerdict::RejectedInvalidSignature,
                        "webhook signature prefix mismatch",
                    ));
                }
            },
            None => sig_raw,
        };
        let Some(tag) = decode_signature_32(encoded_sig, cfg.encoding) else {
            return Err(reject(
                state,
                WebhookIngressVerdict::RejectedInvalidSignature,
                "webhook signature encoding or length is invalid",
            ));
        };

        let timestamp_raw = match endpoint.scheme {
            WebhookAuthScheme::Standard | WebhookAuthScheme::Slack => {
                let raw = match lookup_header_ci(&req.headers, &cfg.timestamp_header) {
                    HeaderLookup::Single(value) => value,
                    HeaderLookup::Missing | HeaderLookup::Duplicate => {
                        return Err(reject(
                            state,
                            WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                            "webhook timestamp header missing or ambiguous",
                        ));
                    }
                };
                validate_timestamp_window(raw, now_ms, cfg.replay_window_secs).map_err(
                    |reason| {
                        reject(
                            state,
                            WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                            reason,
                        )
                    },
                )?;
                Some(raw)
            }
            WebhookAuthScheme::GitHub
            | WebhookAuthScheme::BodyHmac
            | WebhookAuthScheme::StandardWebhooks
            | WebhookAuthScheme::BearerOrPathSecret => None,
        };

        self.hmac_evaluations.fetch_add(1, Ordering::Relaxed);
        if !verify_hmac(
            endpoint.scheme,
            endpoint.timestamp_in_signed_payload,
            &endpoint.secret,
            timestamp_raw,
            &req.body,
            &tag,
        ) {
            return Err(reject(
                state,
                WebhookIngressVerdict::RejectedInvalidSignature,
                "webhook signature verification failed",
            ));
        }
        let signed_timestamp = match endpoint.scheme {
            WebhookAuthScheme::Slack => timestamp_raw.map(str::to_owned),
            WebhookAuthScheme::Standard if endpoint.timestamp_in_signed_payload => {
                timestamp_raw.map(str::to_owned)
            }
            _ => None,
        };
        Ok(ConfiguredHmacProof {
            tag,
            signed_timestamp,
        })
    }

    fn authenticate_standard_webhooks(
        &self,
        state: &mut GatewayState,
        req: &InboundWebhookRequest,
        endpoint: &WebhookEndpoint,
        source_ip: Option<&str>,
        delivery_id: Option<&str>,
        now_ms: u64,
    ) -> Result<StandardWebhooksProof, WebhookIngressDecision> {
        let reject =
            |state: &mut GatewayState, verdict: WebhookIngressVerdict, reason: &'static str| {
                unauth_rejection(
                    state,
                    source_ip,
                    &req.webhook_id,
                    delivery_id.map(str::to_owned),
                    now_ms,
                    verdict,
                    reason,
                )
            };
        let message_id = match lookup_aliased_header(&req.headers, "webhook-id", "svix-id") {
            HeaderLookup::Single(value) if !value.is_empty() => value,
            HeaderLookup::Missing | HeaderLookup::Single(_) => {
                return Err(reject(
                    state,
                    WebhookIngressVerdict::RejectedMissingSignature,
                    "standard webhooks message id is missing",
                ));
            }
            HeaderLookup::Duplicate => {
                return Err(reject(
                    state,
                    WebhookIngressVerdict::RejectedInvalidSignature,
                    "standard webhooks message id is ambiguous",
                ));
            }
        };
        let signature =
            match lookup_aliased_header(&req.headers, "webhook-signature", "svix-signature") {
                HeaderLookup::Single(value) if !value.is_empty() => value,
                HeaderLookup::Missing | HeaderLookup::Single(_) => {
                    return Err(reject(
                        state,
                        WebhookIngressVerdict::RejectedMissingSignature,
                        "standard webhooks signature is missing",
                    ));
                }
                HeaderLookup::Duplicate => {
                    return Err(reject(
                        state,
                        WebhookIngressVerdict::RejectedInvalidSignature,
                        "standard webhooks signature is ambiguous",
                    ));
                }
            };
        let timestamp =
            match lookup_aliased_header(&req.headers, "webhook-timestamp", "svix-timestamp") {
                HeaderLookup::Single(value) => value,
                HeaderLookup::Missing => {
                    return Err(reject(
                        state,
                        WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                        "webhook timestamp header missing or ambiguous",
                    ));
                }
                HeaderLookup::Duplicate => {
                    return Err(reject(
                        state,
                        WebhookIngressVerdict::RejectedInvalidSignature,
                        "standard webhooks timestamp is ambiguous",
                    ));
                }
            };
        validate_timestamp_window(timestamp, now_ms, endpoint.config.replay_window_secs).map_err(
            |reason| {
                reject(
                    state,
                    WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                    reason,
                )
            },
        )?;

        self.hmac_evaluations.fetch_add(1, Ordering::Relaxed);
        let mut mac = crate::hmac_key::hmac_sha256(endpoint.secret.as_bytes());
        mac.update(message_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.as_bytes());
        mac.update(b".");
        mac.update(&req.body);
        let mut matched = None;
        for entry in signature.split_ascii_whitespace().take(16) {
            let Some((version, encoded)) = entry.split_once(',') else {
                continue;
            };
            if version != "v1" {
                continue;
            }
            let Ok(decoded) = BASE64_STANDARD.decode(encoded) else {
                continue;
            };
            let Ok(tag) = <[u8; HMAC_SHA256_TAG_LEN]>::try_from(decoded) else {
                continue;
            };
            if mac.clone().verify_slice(&tag).is_ok() {
                matched = Some(tag);
            }
        }
        let Some(tag) = matched else {
            return Err(reject(
                state,
                WebhookIngressVerdict::RejectedInvalidSignature,
                "webhook signature verification failed",
            ));
        };
        Ok(StandardWebhooksProof {
            timestamp: timestamp.to_owned(),
            tag,
        })
    }
}

struct ConfiguredHmacProof {
    tag: [u8; HMAC_SHA256_TAG_LEN],
    signed_timestamp: Option<String>,
}

struct StandardWebhooksProof {
    timestamp: String,
    tag: [u8; HMAC_SHA256_TAG_LEN],
}

fn unauth_rejection(
    state: &mut GatewayState,
    source_ip: Option<&str>,
    webhook_id: &str,
    delivery_id: Option<String>,
    now_ms: u64,
    verdict: WebhookIngressVerdict,
    reason: &'static str,
) -> WebhookIngressDecision {
    if let Some(ip) = source_ip
        && let Some(retry_secs) = state.record_unauth_ip_failure_and_check_limit(ip, now_ms)
    {
        return build_decision(
            WebhookIngressVerdict::RejectedRateLimited,
            webhook_id,
            delivery_id,
            now_ms,
            Some(retry_secs),
            "unauthenticated source rate limit exceeded",
        );
    }
    build_decision(verdict, webhook_id, delivery_id, now_ms, None, reason)
}

fn verify_hmac(
    scheme: WebhookAuthScheme,
    timestamp_in_signed_payload: bool,
    secret: &WebhookSecret,
    timestamp_raw: Option<&str>,
    body: &[u8],
    decoded_sig: &[u8; HMAC_SHA256_TAG_LEN],
) -> bool {
    let mut mac = crate::hmac_key::hmac_sha256(secret.as_bytes());
    match scheme {
        WebhookAuthScheme::Standard => {
            if timestamp_in_signed_payload {
                if let Some(ts) = timestamp_raw {
                    mac.update(ts.as_bytes());
                    mac.update(b".");
                }
                mac.update(body);
            } else {
                mac.update(body);
            }
        }
        WebhookAuthScheme::GitHub | WebhookAuthScheme::BodyHmac => {
            mac.update(body);
        }
        WebhookAuthScheme::Slack => {
            let Some(ts) = timestamp_raw else {
                return false;
            };
            mac.update(b"v0:");
            mac.update(ts.as_bytes());
            mac.update(b":");
            mac.update(body);
        }
        WebhookAuthScheme::StandardWebhooks | WebhookAuthScheme::BearerOrPathSecret => {
            return false;
        }
    }
    mac.verify_slice(decoded_sig).is_ok()
}

fn validate_timestamp_window(
    raw: &str,
    now_ms: u64,
    replay_window_secs: u32,
) -> Result<i64, &'static str> {
    let Some(ts_secs) = parse_strict_unix_seconds(raw) else {
        return Err("webhook timestamp header is malformed");
    };
    let now_secs = (now_ms / 1000) as i64;
    let replay_window = i64::from(replay_window_secs);
    if ts_secs < now_secs.saturating_sub(replay_window)
        || ts_secs > now_secs.saturating_add(MAX_FUTURE_SKEW_SECS)
    {
        return Err("webhook timestamp is outside the accepted replay window");
    }
    Ok(ts_secs)
}

fn verify_bearer_or_path_secret(req: &InboundWebhookRequest, secret: &WebhookSecret) -> bool {
    let path = lookup_header_ci(&req.headers, "x-goat-internal-path-secret");
    let authorization = lookup_header_ci(&req.headers, "authorization");
    let header_secret = lookup_header_ci(&req.headers, "x-webhook-secret");
    let candidates = [
        match path {
            HeaderLookup::Missing => None,
            HeaderLookup::Single(value) => Some(value.as_bytes()),
            HeaderLookup::Duplicate => Some(&[] as &[u8]),
        },
        match authorization {
            HeaderLookup::Missing => None,
            HeaderLookup::Single(value) => {
                Some(parse_bearer_authorization(value).unwrap_or("").as_bytes())
            }
            HeaderLookup::Duplicate => Some(&[] as &[u8]),
        },
        match header_secret {
            HeaderLookup::Missing => None,
            HeaderLookup::Single(value) => Some(value.as_bytes()),
            HeaderLookup::Duplicate => Some(&[] as &[u8]),
        },
    ];
    // Keyed digests of equal length: the candidate's tag is checked against the secret's with
    // the constant-time `verify_slice`, so neither length nor content leaks through timing.
    let key = Sha256::digest(secret.as_bytes());
    let expected = {
        let mut mac = crate::hmac_key::hmac_sha256(&key);
        mac.update(secret.as_bytes());
        mac.finalize().into_bytes()
    };
    let mut saw_candidate = false;
    let mut all_match = true;
    for candidate in candidates.into_iter().flatten() {
        saw_candidate = true;
        let mut mac = crate::hmac_key::hmac_sha256(&key);
        mac.update(candidate);
        let matches = mac.verify_slice(&expected).is_ok();
        all_match = matches && all_match;
    }
    saw_candidate && all_match
}

fn parse_bearer_authorization(raw: &str) -> Option<&str> {
    let (scheme, value) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || value.is_empty()
        || !value.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return None;
    }
    Some(value)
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

fn resolve_delivery_id(req: &InboundWebhookRequest, scheme: WebhookAuthScheme) -> DeliveryIdParse {
    if req.delivery_id.is_some() {
        return parse_delivery_id(req.delivery_id.as_deref());
    }
    if scheme == WebhookAuthScheme::GitHub {
        return match lookup_header_ci(&req.headers, "X-GitHub-Delivery") {
            HeaderLookup::Missing => DeliveryIdParse::Valid(None),
            HeaderLookup::Duplicate => DeliveryIdParse::Invalid,
            HeaderLookup::Single(val) => parse_delivery_id(Some(val)),
        };
    }
    if scheme == WebhookAuthScheme::StandardWebhooks {
        return match lookup_aliased_header(&req.headers, "webhook-id", "svix-id") {
            HeaderLookup::Single(value) => parse_delivery_id(Some(value)),
            HeaderLookup::Missing | HeaderLookup::Duplicate => DeliveryIdParse::Valid(None),
        };
    }
    for name in ["Idempotency-Key", "X-Webhook-Id"] {
        match lookup_header_ci(&req.headers, name) {
            HeaderLookup::Missing => {}
            HeaderLookup::Duplicate => return DeliveryIdParse::Invalid,
            HeaderLookup::Single(value) => return parse_delivery_id(Some(value)),
        }
    }
    DeliveryIdParse::Valid(None)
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

enum HeaderLookup<'a> {
    Missing,
    Single(&'a str),
    Duplicate,
}

fn lookup_header_ci<'a>(headers: &'a BTreeMap<String, String>, name: &str) -> HeaderLookup<'a> {
    let mut found: Option<&'a str> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case(name) {
            if found.is_some() {
                return HeaderLookup::Duplicate;
            }
            found = Some(v.as_str());
        }
    }
    match found {
        Some(v) => HeaderLookup::Single(v),
        None => HeaderLookup::Missing,
    }
}

fn lookup_aliased_header<'a>(
    headers: &'a BTreeMap<String, String>,
    primary: &str,
    alias: &str,
) -> HeaderLookup<'a> {
    let primary = lookup_header_ci(headers, primary);
    let alias = lookup_header_ci(headers, alias);
    match (primary, alias) {
        (HeaderLookup::Duplicate, _) | (_, HeaderLookup::Duplicate) => HeaderLookup::Duplicate,
        (HeaderLookup::Missing, value) | (value, HeaderLookup::Missing) => value,
        (HeaderLookup::Single(a), HeaderLookup::Single(b)) if a == b => HeaderLookup::Single(a),
        (HeaderLookup::Single(_), HeaderLookup::Single(_)) => HeaderLookup::Duplicate,
    }
}

fn parse_strict_unix_seconds(raw: &str) -> Option<i64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>().ok()
}

fn decode_signature_32(
    encoded: &str,
    encoding: WebhookSignatureEncoding,
) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    match encoding {
        WebhookSignatureEncoding::Hex => decode_hex_32(encoded),
        WebhookSignatureEncoding::Base64 => {
            let decoded = BASE64_STANDARD.decode(encoded).ok()?;
            decoded.try_into().ok()
        }
    }
}

fn decode_hex_32(raw: &str) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    let bytes = raw.as_bytes();
    if bytes.len() != HMAC_SHA256_TAG_LEN * 2 {
        return None;
    }
    let mut out = [0u8; HMAC_SHA256_TAG_LEN];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

enum DeliveryIdParse {
    Valid(Option<String>),
    Invalid,
}

fn parse_delivery_id(raw: Option<&str>) -> DeliveryIdParse {
    let Some(value) = raw else {
        return DeliveryIdParse::Valid(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return DeliveryIdParse::Valid(None);
    }
    if trimmed.len() > MAX_DELIVERY_ID_LEN || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return DeliveryIdParse::Invalid;
    }
    DeliveryIdParse::Valid(Some(trimmed.to_owned()))
}

fn signed_replay_key(
    scheme: WebhookAuthScheme,
    signed_timestamp: Option<&str>,
    decoded_sig: &[u8; HMAC_SHA256_TAG_LEN],
    body: &[u8],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update([scheme.domain_byte()]);
    match signed_timestamp {
        Some(ts) => {
            hasher.update([1u8]);
            hasher.update((ts.len() as u64).to_le_bytes());
            hasher.update(ts.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    hasher.update(decoded_sig);
    hasher.update(body);
    let digest = hasher.finalize();
    format!("sha256:{}", encode_hex_lower(&digest))
}
