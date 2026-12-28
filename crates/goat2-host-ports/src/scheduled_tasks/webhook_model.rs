//! Webhook routine model of the scheduled tasks: signature, dedupe and filter settings, the
//! gateway sync port, owner-made requests and recorded deliveries with their stored request.
//! Re-exported from [super], so every path stays `crate::scheduled_tasks::...`.

use serde::{Deserialize, Serialize};

use super::{TaskRecord, format_rfc3339_ms};

/// Non-secret metadata describing webhook signature verification.
/// Never carries a raw webhook secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookSignature {
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default)]
    pub secret_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
    /// HMAC flavour: `hmac` (default when unset), `github`, `slack` or `standard_webhooks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

/// The signature schemes a webhook routine accepts ([StoredWebhookSignature::scheme]).
pub const WEBHOOK_SIGNATURE_SCHEMES: [&str; 4] = ["hmac", "github", "slack", "standard_webhooks"];

/// `webhookAuth` of a routine without a signature: the URL token in the path, a Bearer token or
/// `X-Webhook-Secret`.
pub const WEBHOOK_AUTH_URL_TOKEN: &str = "url_token";

impl StoredWebhookSignature {
    /// The scheme in effect (`hmac` when unset).
    pub fn effective_scheme(&self) -> &str {
        self.scheme.as_deref().unwrap_or("hmac")
    }
}

/// Deduplication / coalescing rules for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookDedupe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_window_seconds: Option<u32>,
}

/// Predicate operators supported by webhook payload filters (GOAT 1 parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredWebhookFilterOp {
    Equals,
    NotEquals,
    StartsWith,
    In,
    Exists,
}

/// Single JSON-path filter predicate for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookFilter {
    pub path: String,
    pub op: StoredWebhookFilterOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

/// A routine's ingress path or public address. It carries the URL token, so `Debug` never shows it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct WebhookPath(pub String);

impl std::fmt::Debug for WebhookPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookPath(<redacted>)")
    }
}

/// Keeps the ingress gateway in step with webhook routines. Installed by the host
/// ([ScheduledTaskService::install_webhook_sync]); the service calls it after every write that can
/// change a routine's endpoint, and the owner test and replay actions enqueue through it.
pub trait WebhookEndpointSync: Send + Sync {
    /// Register, update, hold or remove the endpoint of `task_id`. `task` is `None` when the
    /// task is gone; a task that is no longer a webhook is removed too. `new_secret` is a raw
    /// signing secret given by this save (never stored by the scheduler).
    fn sync(
        &self,
        task_id: &str,
        task: Option<&TaskRecord>,
        new_secret: Option<&str>,
    ) -> Result<(), String>;

    /// The address a relay serves for the routine, URL token included, when there is one.
    fn public_address(&self, _task: &TaskRecord) -> Option<WebhookPath> {
        None
    }

    /// The signing secret of a routine's endpoint, to take it out of what its own sender wrote.
    fn signing_secret(&self, _task_id: &str) -> Option<super::webhook_scrub::WebhookSecret> {
        None
    }

    /// Queue an owner-made request (test or replay) for the scheduler's webhook intake.
    fn enqueue(
        &self,
        delivery: &goat2_host_gateway::gateway::store::PendingWebhook,
    ) -> Result<(), String>;
}

/// Persisted webhook delivery record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookDeliveryRecord {
    pub id: String,
    pub task_id: String,
    pub received_at_ms: i64,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
    /// The stored request, read only for a single delivery.
    pub request: Option<WebhookRequestLog>,
}

/// The request a delivery stored: redacted query and headers, a body cut at
/// [WEBHOOK_DELIVERY_LOG_BODY_LIMIT] (GOAT 1 parity) and the rendered prompt.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct WebhookRequestLog {
    pub query: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: String,
    /// The stored body is not the exact request (cut at the limit, or not UTF-8): no replay.
    pub body_truncated: bool,
    pub rendered_prompt: Option<String>,
}

impl std::fmt::Debug for WebhookRequestLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookRequestLog")
            .field("body_len", &self.body.len())
            .field("body_truncated", &self.body_truncated)
            .finish_non_exhaustive()
    }
}

/// An owner-made test request for webhook routine `task_id` (`body` defaults to `{}`), marked
/// `x-goat-test: 1`. The WebSocket `test_webhook_task` and CLI `schedule run` queue it in the
/// gateway outbox, so it goes through the same intake as a real request.
/// Delivery id prefixes of owner-made requests ([owner_test_webhook], replay): their sender was
/// never verified, so their deliveries record `signatureVerified: false`.
pub const OWNER_TEST_PREFIX: &str = "whtest-";
pub const OWNER_REPLAY_PREFIX: &str = "whreplay-";

/// Whether delivery `id` is an owner-made test or replay request.
pub fn is_owner_webhook(id: &str) -> bool {
    id.starts_with(OWNER_TEST_PREFIX) || id.starts_with(OWNER_REPLAY_PREFIX)
}

pub fn owner_test_webhook(
    task_id: &str,
    body: Option<String>,
    now_ms: i64,
) -> goat2_host_gateway::gateway::store::PendingWebhook {
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("content-type".to_owned(), "application/json".to_owned());
    headers.insert("x-goat-test".to_owned(), "1".to_owned());
    goat2_host_gateway::gateway::store::PendingWebhook {
        delivery_id: format!("{OWNER_TEST_PREFIX}{}", uuid::Uuid::new_v4().simple()),
        webhook_id: task_id.to_owned(),
        body: body.unwrap_or_else(|| "{}".to_owned()).into_bytes(),
        headers,
        path: format!("/v1/hooks/{task_id}"),
        query: String::new(),
        received_at_ms: u64::try_from(now_ms).unwrap_or(0),
    }
}

/// Bytes of a delivery's body kept for inspection and replay (GOAT 1 parity, 64 KiB).
pub const WEBHOOK_DELIVERY_LOG_BODY_LIMIT: usize = 64 * 1024;
/// Characters of a delivery's rendered prompt kept for inspection (GOAT 1 parity).
pub const WEBHOOK_DELIVERY_LOG_PROMPT_LIMIT: usize = 64 * 1024;

impl WebhookRequestLog {
    /// Log `pending`: its body is cut at [WEBHOOK_DELIVERY_LOG_BODY_LIMIT] on a UTF-8 boundary.
    pub fn from_pending(
        pending: &goat2_host_gateway::gateway::store::PendingWebhook,
        rendered_prompt: Option<&str>,
    ) -> Self {
        let cut = pending.body.len().min(WEBHOOK_DELIVERY_LOG_BODY_LIMIT);
        let (body, exact) = match std::str::from_utf8(&pending.body[..cut]) {
            Ok(text) => (text.to_owned(), cut == pending.body.len()),
            Err(err) => {
                let valid = &pending.body[..err.valid_up_to()];
                (String::from_utf8_lossy(valid).into_owned(), false)
            }
        };
        Self {
            query: pending.query.clone(),
            headers: pending.headers.clone(),
            body,
            body_truncated: !exact,
            rendered_prompt: rendered_prompt
                .map(|p| p.chars().take(WEBHOOK_DELIVERY_LOG_PROMPT_LIMIT).collect()),
        }
    }
}

impl WebhookDeliveryRecord {
    pub fn to_view(&self) -> WebhookDeliveryView {
        WebhookDeliveryView {
            id: self.id.clone(),
            task_id: self.task_id.clone(),
            received_at: format_rfc3339_ms(self.received_at_ms),
            method: self.method.clone(),
            content_type: self.content_type.clone(),
            body_bytes: self.body_bytes,
            outcome: self.outcome.clone(),
            signature_verified: self.signature_verified,
            pending_window: self.pending_window,
            firing_accepted: self.firing_accepted,
            missing_fields: self.missing_fields.clone(),
            error: self.error.clone(),
            query: self.request.as_ref().map(|r| r.query.clone()),
            headers: self.request.as_ref().map(|r| r.headers.clone()),
            body: self.request.as_ref().map(|r| r.body.clone()),
            body_truncated: self.request.as_ref().map(|r| r.body_truncated),
            rendered_prompt: self
                .request
                .as_ref()
                .and_then(|r| r.rendered_prompt.clone()),
        }
    }
}

/// Public API view of a recorded webhook delivery (exact GOAT 1 field names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryView {
    pub id: String,
    pub task_id: String,
    pub received_at: String,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendered_prompt: Option<String>,
}

impl From<WebhookDeliveryView> for goat2_contracts::ScheduledTaskWebhookDelivery {
    fn from(v: WebhookDeliveryView) -> Self {
        Self {
            id: v.id,
            task_id: v.task_id,
            received_at: v.received_at,
            method: v.method,
            content_type: v.content_type,
            body_bytes: v.body_bytes,
            outcome: v.outcome,
            signature_verified: v.signature_verified,
            pending_window: v.pending_window,
            firing_accepted: v.firing_accepted,
            missing_fields: v.missing_fields,
            error: v.error,
            query: v.query,
            headers: v.headers,
            body: v.body,
            body_truncated: v.body_truncated,
            rendered_prompt: v.rendered_prompt,
            filter_reason: None,
            ingress_rejected: None,
            http_status: None,
            replay_of_delivery_id: None,
        }
    }
}
