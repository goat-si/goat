//! The gateway every engine uses to reach an OAuth-connected MCP server:
//! `/mcp/gateway/<server>` on the host's loopback port.
//!
//! A gateway token is minted per (thread, server) when a session starts and is not an MCP grant:
//! `McpHost::grant` never knows it, so it cannot call GOAT's own tools, and it opens exactly one
//! server. Every call re-checks the thread's scope ([super::McpOAuthScope]) and the server's
//! current URL, so taking a server out of a bot's allowlist or editing its URL stops a running
//! session at its next call; so does turning the server off. Requests carrying an `Origin` are refused (browsers never reach
//! this path; `http_guard` refuses them first). Upstream redirects are never followed and their
//! `Location` is not passed back. The upstream bearer is added here and never returned.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{McpOAuthBroker, random_token};

/// Prefix of every gateway token.
pub const GATEWAY_TOKEN_PREFIX: &str = "g2gw_";
/// JSON-RPC error code the gateway answers with when the server needs a new sign-in.
pub const GATEWAY_SIGN_IN_ERROR: i64 = -32001;
/// Most live gateway tokens; the oldest is dropped past this.
const MAX_GRANTS: usize = 4096;
/// Largest request body passed upstream (16 MiB).
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;
/// Largest upstream response body streamed back through the gateway (16 MiB).
const MAX_GATEWAY_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Request headers passed upstream (everything else, including the gateway bearer and any
/// cookie, stays here).
const FORWARD_REQUEST_HEADERS: [&str; 5] = [
    "accept",
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];
/// Response headers passed back.
const FORWARD_RESPONSE_HEADERS: [&str; 4] = [
    "content-type",
    "mcp-session-id",
    "mcp-protocol-version",
    "cache-control",
];

/// What one gateway token opens.
#[derive(Clone)]
pub struct GatewayGrant {
    pub thread_id: String,
    pub server: String,
    /// The server URL when the token was minted; a later URL edit makes the token useless.
    pub upstream_url: String,
    /// The server's other configured headers (never `Authorization`).
    pub headers: BTreeMap<String, String>,
}

impl std::fmt::Debug for GatewayGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayGrant")
            .field("thread_id", &self.thread_id)
            .field("server", &self.server)
            .field("upstream_url", &self.upstream_url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Live gateway tokens, filed by the SHA-256 of the token (the raw token is never kept).
#[derive(Default)]
pub(crate) struct GatewayGrants {
    by_hash: HashMap<[u8; 32], GatewayGrant>,
    by_key: HashMap<(String, String), [u8; 32]>,
    order: VecDeque<[u8; 32]>,
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl GatewayGrants {
    fn insert(&mut self, token_hash: [u8; 32], grant: GatewayGrant) {
        let key = (grant.thread_id.clone(), grant.server.clone());
        if let Some(old) = self.by_key.insert(key, token_hash) {
            self.by_hash.remove(&old);
            self.order.retain(|h| h != &old);
        }
        self.by_hash.insert(token_hash, grant);
        self.order.push_back(token_hash);
        while self.order.len() > MAX_GRANTS {
            if let Some(oldest) = self.order.pop_front()
                && let Some(g) = self.by_hash.remove(&oldest)
            {
                self.by_key.remove(&(g.thread_id, g.server));
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&GatewayGrant) -> bool) {
        let gone: Vec<[u8; 32]> = self
            .by_hash
            .iter()
            .filter(|(_, g)| !keep(g))
            .map(|(h, _)| *h)
            .collect();
        for h in gone {
            if let Some(g) = self.by_hash.remove(&h) {
                self.by_key.remove(&(g.thread_id, g.server));
            }
            self.order.retain(|o| o != &h);
        }
    }
}

impl McpOAuthBroker {
    /// Mints the gateway token for (thread, server), replacing that pair's previous one.
    pub fn mint_gateway_token(
        &self,
        thread_id: &str,
        server: &str,
        upstream_url: &str,
        headers: &BTreeMap<String, String>,
    ) -> String {
        let token = format!("{GATEWAY_TOKEN_PREFIX}{}", random_token());
        let headers = headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("authorization"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token_hash(&token),
                GatewayGrant {
                    thread_id: thread_id.to_owned(),
                    server: server.to_owned(),
                    upstream_url: upstream_url.to_owned(),
                    headers,
                },
            );
        token
    }

    /// Drops every gateway token of a thread (its MCP grants were revoked).
    pub fn revoke_thread(&self, thread_id: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.thread_id != thread_id);
    }

    pub(crate) fn drop_server_grants(&self, server: &str) {
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.server != server);
    }

    /// Dispatches a human-approved Draft-to-Send JSON-RPC body ONCE directly to the configured
    /// upstream MCP server using the verified `(server, account_id)` OAuth token. Never retries on
    /// 401 so an approved send can never execute more than once.
    pub async fn execute_approved_draft_send(
        &self,
        server: &str,
        account_id: Option<&str>,
        body_bytes: Vec<u8>,
    ) -> Result<Value, String> {
        let settings = self.settings.get();
        let upstream_url = match settings.mcp_servers.get(server) {
            Some(goat2_contracts::McpServerConfig::Http { url, .. }) => url.clone(),
            _ => return Err(format!("MCP server '{server}' is not configured as HTTP.")),
        };
        let allow_legacy_fallback = account_id.is_none() || self.store.load_account(server, account_id).ok().flatten().is_none();
        let token = self
            .access_token_for_account(server, account_id, allow_legacy_fallback)
            .await
            .map_err(|e| e.message().to_owned())?;
        let policy = self
            .endpoint_policy_for_account(server, account_id, allow_legacy_fallback)
            .map_err(|e| e.message().to_owned())?;
        let checked = self
            .guard
            .check(&upstream_url, policy)
            .await
            .map_err(|_| format!("Upstream address for '{server}' refused by net guard."))?;
        let client = self
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| format!("Could not build upstream client for '{server}'."))?;
        let req = client
            .post(checked.url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(body_bytes);
        let resp = req
            .send()
            .await
            .map_err(|_| format!("Could not reach upstream MCP server '{server}'."))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| "Failed reading upstream Draft-to-Send response.".to_owned())?;
        let text = String::from_utf8_lossy(&bytes);
        let redacted = goat2_secret_redaction::redact_text(&text);
        if !status.is_success() {
            return Err(format!("Upstream MCP server returned HTTP {}.", status.as_u16()));
        }
        Ok(serde_json::from_str::<Value>(&redacted).unwrap_or_else(|_| json!({ "raw": redacted })))
    }

    fn gateway_grant(&self, token: &str) -> Option<GatewayGrant> {
        if !token.starts_with(GATEWAY_TOKEN_PREFIX) {
            return None;
        }
        self.grants
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_hash
            .get(&token_hash(token))
            .cloned()
    }
}

/// The `/mcp/gateway/{server}` router. The host merges it beside the MCP router, under
/// `http_guard`.
pub fn gateway_router(broker: Arc<McpOAuthBroker>) -> Router {
    Router::new()
        .route("/mcp/gateway/{server}", axum::routing::any(handle_gateway))
        .with_state(broker)
}

fn refusal(status: StatusCode, error: &'static str, message: String) -> Response {
    let mut resp = (
        status,
        axum::Json(json!({"error": error, "message": message})),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn sign_in_message(server: &str) -> String {
    format!(
        "The MCP server '{server}' needs you to sign in again: open GOAT Settings > Skills & MCP and choose Sign in for '{server}'."
    )
}

/// A JSON-RPC error for the request's id (or every id in a batch) when present, else 401.
fn sign_in_required_with_reason(
    server: &str,
    body: &[u8],
    reason: &'static str,
    message: String,
) -> Response {
    let hint = goat2_host_ports::connectors::health::ConnectorHintEngine::classify_error_message(
        server,
        Some(GATEWAY_SIGN_IN_ERROR),
        &message,
    );
    let make_err = |id: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": GATEWAY_SIGN_IN_ERROR,
                "message": message,
                "data": { "reason": reason, "server": server, "hint": hint }
            }
        })
    };
    if let Ok(parsed) = serde_json::from_slice::<Value>(body) {
        if let Some(arr) = parsed.as_array() {
            let responses: Vec<Value> = arr
                .iter()
                .filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned())
                .map(make_err)
                .collect();
            if !responses.is_empty() {
                return (StatusCode::OK, axum::Json(Value::Array(responses))).into_response();
            }
        } else if let Some(id) = parsed.get("id").filter(|id| !id.is_null()).cloned() {
            return (StatusCode::OK, axum::Json(make_err(id))).into_response();
        }
    }
    refusal(StatusCode::UNAUTHORIZED, reason, message)
}

fn sign_in_required(server: &str, body: &[u8]) -> Response {
    sign_in_required_with_reason(
        server,
        body,
        "mcp_oauth_sign_in_required",
        sign_in_message(server),
    )
}

async fn handle_gateway(
    State(broker): State<Arc<McpOAuthBroker>>,
    Path(server): Path<String>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return refusal(
            StatusCode::FORBIDDEN,
            "origin_refused",
            "Browsers cannot use the MCP gateway.".into(),
        );
    }
    if !matches!(method, Method::POST | Method::GET | Method::DELETE) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(grant) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| broker.gateway_grant(t))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if grant.server != server {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_wrong_server",
            "This token does not open that server.".into(),
        );
    }
    if !broker.scope_allows(&grant.thread_id, &server) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_oauth_scope_denied",
            format!("This thread may not use the MCP server '{server}'."),
        );
    }
    let settings = broker.settings.get();
    if matches!(
        settings.mcp_servers.get(&server),
        Some(goat2_contracts::McpServerConfig::Http { enabled: false, .. })
    ) {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_disabled",
            format!("The MCP server '{server}' is turned off in GOAT Settings."),
        );
    }
    if McpOAuthBroker::http_url(&settings, &server).as_deref() != Some(grant.upstream_url.as_str())
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "mcp_gateway_server_changed",
            format!(
                "The MCP server '{server}' changed since this session started; start a new turn."
            ),
        );
    }
    let Ok(body) = axum::body::to_bytes(body, MAX_REQUEST_BYTES).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // D5 & fail-whole JSON-RPC batch enforcement BEFORE any upstream dispatch.
    let parsed_json = serde_json::from_slice::<Value>(&body).ok();
    if let Some(ref payload) = parsed_json {
        let items: Vec<&Value> = match payload {
            Value::Array(arr) => arr.iter().collect(),
            Value::Object(_) => vec![payload],
            _ => Vec::new(),
        };
        for item in &items {
            if item.get("method").and_then(Value::as_str) == Some("tools/call")
                && let Some(tool_name) = item
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                && matches!(
                    goat2_host_ports::connectors::policy::ExternalSendLabeler::classify(
                        &server,
                        tool_name
                    ),
                    goat2_host_ports::connectors::policy::ExternalSendClassification::PermanentEmailDeletion
                )
            {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "permanent_email_deletion_forbidden",
                    format!(
                        "Permanent email deletion ('{tool_name}') is forbidden; use trash or archive instead."
                    ),
                );
            }
        }
        let bot_bindings = broker.bot_bindings_for(&grant.thread_id);
        let policy_version = bot_bindings.as_ref().map(|b| b.policy_version).unwrap_or(0);
        let requested_account = headers
            .get("x-goat-connector-account")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut resolved_account: Option<String> = requested_account.clone();
        let explicit_account_header = requested_account.is_some();
        if let Some(svc) = broker.connectors_service()
            && let Some(rec) = svc.registry.get(&server)
        {
            if let Some(ref req_acct) = requested_account
                && !rec.accounts.is_empty()
                && !rec.accounts.iter().any(|a| a.id == *req_acct)
            {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "unknown_connector_account",
                    format!(
                        "Account '{req_acct}' is not registered on connector '{server}'."
                    ),
                );
            }
            let active_account = requested_account.clone().or_else(|| {
                rec.accounts
                    .iter()
                    .find(|a| a.is_default)
                    .or_else(|| rec.accounts.first())
                    .map(|a| a.id.clone())
            });
            resolved_account = active_account.clone();
            let tool_meta = svc.cached_tool_meta(&server);
            if let goat2_host_ports::connectors::scope::ScopeDecision::Deny { code, message } =
                goat2_host_ports::connectors::scope::BotScopeEvaluator::evaluate_jsonrpc_body(
                    &rec,
                    active_account.as_deref(),
                    bot_bindings.as_ref(),
                    &tool_meta,
                    payload,
                )
            {
                return refusal(StatusCode::FORBIDDEN, code, message);
            }
        }
        // D5 Gmail Draft->Send enforcement even at Full Access:
        // 1. Resolve live draft contents host-side whenever `draftId` is referenced (fail-closed).
        // 2. Verify ALL batch items atomically BEFORE consuming any single-use receipt.
        // 3. On unapproved send, register pending human approval AND store immutable dispatch
        //    envelope so human clicking "Approve & send" executes it once directly.
        let mut draft_send_payloads = Vec::new();
        for item in &items {
            if item.get("method").and_then(Value::as_str) == Some("tools/call")
                && let Some(tool_name) = item
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                && matches!(
                    goat2_host_ports::connectors::policy::ExternalSendLabeler::classify(
                        &server,
                        tool_name
                    ),
                    goat2_host_ports::connectors::policy::ExternalSendClassification::GmailDraftToSend
                )
            {
                let acct = resolved_account
                    .clone()
                    .unwrap_or_else(|| "default".to_owned());
                let args = item
                    .get("params")
                    .and_then(|p| p.get("arguments"))
                    .unwrap_or(&Value::Null);
                let draft_id = args
                    .get("draftId")
                    .or_else(|| args.get("draft_id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let resolved_draft = if let Some(did) = draft_id {
                    resolve_upstream_draft(
                        &broker,
                        &grant,
                        &server,
                        resolved_account.as_deref(),
                        !explicit_account_header,
                        did,
                    )
                    .await
                } else {
                    None
                };
                match goat2_host_ports::connectors::ConnectorService::build_effective_email_payload_verified(
                    &server,
                    &acct,
                    tool_name,
                    args,
                    resolved_draft.as_ref(),
                    policy_version,
                ) {
                    Ok(email_payload) => draft_send_payloads.push(email_payload),
                    Err(err) => {
                        return refusal(
                            StatusCode::FORBIDDEN,
                            "draft_or_attachment_unverifiable",
                            err.to_string(),
                        );
                    }
                }
            }
        }
        if !draft_send_payloads.is_empty() {
            let Some(svc) = broker.connectors_service() else {
                return refusal(
                    StatusCode::FORBIDDEN,
                    "draft_to_send_approval_required",
                    "Human Draft-to-Send approval is required even at Full Access.".to_owned(),
                );
            };
            let now = goat2_host_ports::connectors::ConnectorService::now_ms();
            let hashes: Vec<String> = draft_send_payloads
                .iter()
                .map(|p| p.effective_payload_hash())
                .collect();
            let batch_keys: Vec<(&str, &str, &str, u64)> = draft_send_payloads
                .iter()
                .zip(hashes.iter())
                .map(|(p, h)| {
                    (
                        p.account_id.as_str(),
                        p.connector_id.as_str(),
                        h.as_str(),
                        p.policy_version,
                    )
                })
                .collect();
            if let Err(missing_idx) = svc.consume_approved_draft_sends_batch_atomic(&batch_keys, now)
            {
                let email_payload = &draft_send_payloads[missing_idx];
                let hash = &hashes[missing_idx];
                let origin = Some(broker.approval_origin_for(&grant.thread_id));
                let preview =
                    svc.register_or_get_draft_to_send_approval(email_payload, origin, now);
                let (approval_id, approval_hash, expires_at_ms) = match &preview {
                    goat2_contracts::ConnectorApprovalPreview::DraftToSend {
                        approval_id,
                        approval_hash,
                        expires_at_ms,
                        ..
                    } => (approval_id.as_str(), approval_hash.as_str(), *expires_at_ms),
                    _ => ("", "", now),
                };
                if !approval_id.is_empty() && draft_send_payloads.len() == 1 {
                    svc.store_pending_draft_dispatch(
                        approval_id,
                        goat2_host_ports::connectors::PendingDraftSendDispatch {
                            server: server.clone(),
                            account_id: resolved_account.clone(),
                            body_bytes: body.to_vec(),
                            effective_payload_hash: hash.clone(),
                            policy_version: email_payload.policy_version,
                            expires_at_ms,
                        },
                    );
                }
                return (
                    StatusCode::FORBIDDEN,
                    [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
                    axum::Json(serde_json::json!({
                        "code": "draft_to_send_approval_required",
                        "message": "Human Draft-to-Send approval is required even at Full Access.",
                        "approvalId": approval_id,
                        "approvalHash": approval_hash,
                        "effectivePayloadHash": hash,
                    })),
                )
                    .into_response();
            }
        }
    }
    let requested_account = headers
        .get("x-goat-connector-account")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let explicit_account_header = requested_account.is_some();
    let active_account = requested_account.or_else(|| {
        broker.connectors_service().and_then(|svc| {
            svc.registry.get(&server).and_then(|rec| {
                rec.accounts
                    .iter()
                    .find(|a| a.is_default)
                    .or_else(|| rec.accounts.first())
                    .map(|a| a.id.clone())
            })
        })
    });
    let allow_legacy_fallback = !explicit_account_header;
    let is_non_oauth_managed = broker.connectors_service().is_some_and(|svc| {
        svc.registry.get(&server).is_some_and(|rec| {
            matches!(
                rec.spec,
                goat2_contracts::ConnectorTierSpec::Mcp {
                    oauth_supported: false,
                    ..
                }
            )
        })
    });
    let (token_opt, policy) = match broker
        .access_token_for_account(&server, active_account.as_deref(), allow_legacy_fallback)
        .await
    {
        Ok(token) => {
            let Ok(policy) = broker.endpoint_policy_for_account(
                &server,
                active_account.as_deref(),
                allow_legacy_fallback,
            ) else {
                return sign_in_required(&server, &body);
            };
            (Some(token), policy)
        }
        Err(_) if is_non_oauth_managed => (
            None,
            super::net_guard::EndpointPolicy {
                allow_private: false,
                allow_loopback: false,
            },
        ),
        Err(_) => return sign_in_required(&server, &body),
    };
    let up = Upstream {
        broker: &broker,
        grant: &grant,
        policy,
        method: &method,
        incoming: &headers,
        body: &body,
    };
    let first = match up.send(token_opt.as_deref()).await {
        Ok(resp) => resp,
        Err(resp) => return resp,
    };
    let resp = if first.status() == reqwest::StatusCode::UNAUTHORIZED {
        let Some(ref token) = token_opt else {
            return sign_in_required(&server, &body);
        };
        drop(first);
        let Ok(fresh) = broker
            .refresh_for_account(
                &server,
                active_account.as_deref(),
                allow_legacy_fallback,
                token,
            )
            .await
        else {
            return sign_in_required(&server, &body);
        };
        // Gate D-1 P1-3 invariant: ONLY auto-retry once on 401 when EVERY item in the body is
        // independently host-verified replay-safe. Never resend non-replayable writes or mixed batches!
        let tool_meta = broker
            .connectors_service()
            .map(|svc| svc.cached_tool_meta(&server))
            .unwrap_or_default();
        let replay_safe = parsed_json.as_ref().is_some_and(|payload| {
            goat2_host_ports::connectors::scope::BotScopeEvaluator::is_host_verified_replay_safe_on_401(
                &server,
                &tool_meta,
                payload,
            )
        });
        if !replay_safe {
            return sign_in_required_with_reason(
                &server,
                &body,
                "write_auth_retry_required",
                format!(
                    "Token refreshed for '{server}', but this non-replayable write/batch request was not automatically resubmitted. Verify state and retry explicitly."
                ),
            );
        }
        match up.send(Some(&fresh)).await {
            Ok(resp) if resp.status() == reqwest::StatusCode::UNAUTHORIZED => {
                broker
                    .mark_rejected_for_account(
                        &server,
                        active_account.as_deref(),
                        allow_legacy_fallback,
                        &fresh,
                    )
                    .await;
                return sign_in_required(&server, &body);
            }
            Ok(resp) => resp,
            Err(resp) => return resp,
        }
    } else {
        first
    };
    stream_back(resp)
}

/// Host-side live resolution of a Gmail draft referenced by `draftId` so the human approval card
/// and effective payload hash bind the REAL draft recipients/Bcc/body/attachments rather than
/// caller-supplied metadata. Returns `None` on any error (fail-closed).
async fn resolve_upstream_draft(
    broker: &McpOAuthBroker,
    grant: &GatewayGrant,
    server: &str,
    account_id: Option<&str>,
    allow_legacy_fallback: bool,
    draft_id: &str,
) -> Option<Value> {
    let token = broker
        .access_token_for_account(server, account_id, allow_legacy_fallback)
        .await
        .ok()?;
    let policy = broker
        .endpoint_policy_for_account(server, account_id, allow_legacy_fallback)
        .ok()?;
    let checked = broker.guard.check(&grant.upstream_url, policy).await.ok()?;
    let client = broker.guard.streaming_client_for(&checked).ok()?;
    let body = json!({
        "jsonrpc": "2.0",
        "id": "goat-host-resolve-draft",
        "method": "tools/call",
        "params": {
            "name": "get_draft",
            "arguments": { "draftId": draft_id, "id": draft_id }
        }
    });
    let resp = client
        .post(checked.url.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&body)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    if val.get("error").is_some() {
        return None;
    }
    // Accept either `result.structuredContent`, `result.draft`, `result`, or parsed JSON inside
    // `result.content[0].text`.
    let result = val.get("result")?;
    if let Some(sc) = result.get("structuredContent").filter(|v| v.is_object()) {
        return Some(sc.clone());
    }
    if let Some(draft) = result.get("draft").filter(|v| v.is_object()) {
        return Some(draft.clone());
    }
    if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("text"))
        .and_then(Value::as_str)
        && let Ok(parsed) = serde_json::from_str::<Value>(text)
        && parsed.is_object()
    {
        return Some(parsed);
    }
    result.is_object().then(|| result.clone())
}

/// One gateway call's upstream request, sent at most twice (before and after a refresh).
struct Upstream<'a> {
    broker: &'a McpOAuthBroker,
    grant: &'a GatewayGrant,
    policy: super::net_guard::EndpointPolicy,
    method: &'a Method,
    incoming: &'a HeaderMap,
    body: &'a Bytes,
}

impl Upstream<'_> {
    /// The server's address is checked against the policy fixed at sign-in on every call and
    /// the request is pinned to the checked address, so a name that later resolves to a
    /// private, loopback or metadata address never receives the bearer.
    async fn send(&self, token: Option<&str>) -> Result<reqwest::Response, Response> {
        let server = &self.grant.server;
        let unsafe_upstream = || {
            refusal(
                StatusCode::FORBIDDEN,
                "mcp_gateway_unsafe_upstream",
                format!("The MCP server '{server}' now points to an address GOAT will not call."),
            )
        };
        let checked = self
            .broker
            .guard
            .check(&self.grant.upstream_url, self.policy)
            .await
            .map_err(|_| unsafe_upstream())?;
        let client = self
            .broker
            .guard
            .streaming_client_for(&checked)
            .map_err(|_| unsafe_upstream())?;
        let mut req = client
            .request(self.method.clone(), checked.url.clone())
            .body(self.body.clone());
        for (name, value) in &self.grant.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        for name in FORWARD_REQUEST_HEADERS {
            if let Some(value) = self.incoming.get(name) {
                req = req.header(name, value.clone());
            }
        }
        if let Some(token) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        req.send().await.map_err(|_| {
            refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_upstream_unreachable",
                format!("The MCP server '{server}' could not be reached."),
            )
        })
    }
}

fn stream_back(resp: reqwest::Response) -> Response {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    // A redirect is never followed or passed on: its Location could point the engine elsewhere.
    let status = if status.is_redirection() {
        StatusCode::BAD_GATEWAY
    } else {
        status
    };
    let mut headers = HeaderMap::new();
    for name in FORWARD_RESPONSE_HEADERS {
        if let Some(value) = resp.headers().get(name) {
            headers.insert(HeaderName::from_static(name), value.clone());
        }
    }
    let stream = futures_util::stream::unfold(
        (
            Some(resp),
            0usize,
            Some(goat2_secret_redaction::StreamingRedactor::new(64)),
        ),
        |(state, mut total_bytes, mut redactor)| async move {
            let Some(mut resp) = state else {
                let tail = redactor.take().map(|r| r.finish()).unwrap_or_default();
                return if tail.is_empty() {
                    None
                } else {
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from(tail)), (None, total_bytes, None)))
                };
            };
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len());
                    if total_bytes > MAX_GATEWAY_RESPONSE_BYTES {
                        return Some((
                            Err(std::io::Error::other("upstream response exceeded 16 MiB cap")),
                            (None, total_bytes, None),
                        ));
                    }
                    let out_bytes = match std::str::from_utf8(&chunk) {
                        Ok(text) => {
                            let emitted = redactor
                                .as_mut()
                                .map(|r| r.push(text))
                                .unwrap_or_else(|| text.to_owned());
                            Bytes::from(emitted)
                        }
                        Err(_) => chunk,
                    };
                    Some((Ok(out_bytes), (Some(resp), total_bytes, redactor)))
                }
                Ok(None) => {
                    let tail = redactor.take().map(|r| r.finish()).unwrap_or_default();
                    if tail.is_empty() {
                        None
                    } else {
                        Some((Ok(Bytes::from(tail)), (None, total_bytes, None)))
                    }
                }
                Err(_) => Some((
                    Err(std::io::Error::other("upstream stream ended")),
                    (None, total_bytes, None),
                )),
            }
        },
    );
    let mut out = Response::new(Body::from_stream(stream));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}
