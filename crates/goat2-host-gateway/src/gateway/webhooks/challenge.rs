//! The address checks a sender makes before it delivers anything. They are answered at once and never reach the outbox,
//! so setting up a webhook starts no run.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::request_parts::is_json;
use super::*;

/// Longest challenge that is echoed.
pub const MAX_CHALLENGE_BYTES: usize = 1024;
/// Slack's check is a few short fields. A larger body is an event, and is not parsed here.
const MAX_CHECK_BODY_BYTES: usize = 16 * 1024;

/// The 200 answer an address check waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeReply {
    pub content_type: &'static str,
    pub body: String,
}

impl IntoResponse for ChallengeReply {
    fn into_response(self) -> Response {
        let headers = [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(self.content_type),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ];
        (StatusCode::OK, headers, self.body).into_response()
    }
}

/// The answer to Slack's url_verification. The caller has verified the request's signature.
pub(super) fn slack_url_verification(req: &InboundWebhookRequest) -> Option<ChallengeReply> {
    #[derive(serde::Deserialize)]
    struct Check {
        r#type: String,
        challenge: String,
    }
    if req.body.len() > MAX_CHECK_BODY_BYTES || !is_json(&req.headers) {
        return None;
    }
    let check: Check = serde_json::from_slice(&req.body).ok()?;
    if check.r#type != "url_verification"
        || !(1..=MAX_CHALLENGE_BYTES).contains(&check.challenge.len())
    {
        return None;
    }
    Some(ChallengeReply {
        content_type: "application/json",
        body: serde_json::json!({ "challenge": check.challenge }).to_string(),
    })
}

/// The token and challenge of hub.mode=subscribe. A name that repeats makes the check invalid.
fn hub_check(query: &str) -> Option<(String, String)> {
    let mut fields: [Option<String>; 3] = Default::default();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let slot = match name.as_ref() {
            "hub.mode" => &mut fields[0],
            "hub.verify_token" => &mut fields[1],
            "hub.challenge" => &mut fields[2],
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let [mode, token, challenge] = fields;
    let challenge = challenge.filter(|c| {
        (1..=MAX_CHALLENGE_BYTES).contains(&c.len())
            && c.bytes().all(|b| (0x20..=0x7e).contains(&b))
    })?;
    (mode? == "subscribe").then_some((token?, challenge))
}

impl WebhookIngressGateway {
    /// Answer a GET address check (GET /v1/hooks/{id}?hub.mode=subscribe&hub.verify_token=...&hub.challenge=...) of a
    /// webhook that was given a verify token ([GatewayStore::set_get_challenge_token]). Everything else is
    /// UnknownEndpoint, so a GET shows nothing about a webhook. It never starts a run.
    pub fn answer_get_challenge(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<ChallengeReply, WebhookGatewayError> {
        let answer = self.checked_get_challenge(req);
        // A webhook that answers no GET says so to anyone; only a wrong check is a failed sender.
        if let Ok(None) = answer {
            self.record_unauth_failure(req, (self.clock)());
            self.audit_refusal(req, "GET", &Err(WebhookGatewayError::UnknownEndpoint));
        }
        let body = answer?.ok_or(WebhookGatewayError::UnknownEndpoint)?;
        Ok(ChallengeReply {
            content_type: "text/plain; charset=utf-8",
            body,
        })
    }

    /// The challenge to echo, or None for a wrong check of a webhook that answers them.
    fn checked_get_challenge(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<Option<String>, WebhookGatewayError> {
        const UNKNOWN: WebhookGatewayError = WebhookGatewayError::UnknownEndpoint;
        let store = self.store.as_ref().ok_or(UNKNOWN)?;
        let _endpoint_guard = self.endpoint_guard(&req.webhook_id);
        let _secrets = store.use_secrets();
        let expected = store
            .get_challenge_token(&req.webhook_id)
            .map_err(|e| WebhookGatewayError::Storage(e.kind()))?
            .ok_or(UNKNOWN)?;
        self.sync_endpoint_from_store_locked(&req.webhook_id)?;
        let endpoint = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let entry = state.endpoints.get(&req.webhook_id).ok_or(UNKNOWN)?;
            entry.endpoint.clone()
        };
        let query = req.internal_header("x-goat-internal-query").unwrap_or("");
        let Some((token, challenge)) = hub_check(query) else {
            return Ok(None);
        };
        let proven = expected.matches(token.as_bytes()) && self.url_secret_accepted(req, &endpoint);
        Ok(proven.then_some(challenge))
    }

    /// Whether a GET's path segment fits the webhook: the declared URL secret, or for a URL-token webhook its token.
    fn url_secret_accepted(&self, req: &InboundWebhookRequest, endpoint: &WebhookEndpoint) -> bool {
        let sent = req.internal_header("x-goat-internal-path-secret");
        match (&endpoint.url_secret, sent) {
            (Some(declared), sent) => declared.matches(sent),
            (None, None) => true,
            (None, Some(_)) if req.refuse_undeclared_url_secret => false,
            (None, Some(sent)) if endpoint.scheme == WebhookAuthScheme::BearerOrPathSecret => {
                endpoint
                    .live_secrets((self.clock)())
                    .any(|(_, secret)| secret.matches(sent.as_bytes()))
            }
            (None, Some(_)) => true,
        }
    }
}
