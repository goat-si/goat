//! Pen 2 Cross-Machine External MCP Execution Proxy (`POST /peer/mcp/proxy/{connector_id}`).
//!
//! Security invariants (Gate D-1 P1-6):
//! - Mounted strictly on the peer router behind `require_peer_capability(PeerCapability::ExecuteRemoteMcp)`.
//!   Never mounted on the UI or phone listener (phones preserve the one-hop invariant).
//! - Executing peer independently enforces local connector existence, enabled state, consented
//!   `surface_hash`, bot scope (`BotScopeEvaluator` fail-whole batch), and D5 guards.
//! - Zero raw tokens, OAuth credentials, or host internal env ever cross Pen 2.
//! - Enforces 16 MiB request/response cap, 16-slot isolated LRU pool, and `Cache-Control: no-store`.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use goat2_contracts::{BotConnectorBindings, ConnectorTierSpec, is_valid_connector_id};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::peer_proxy::{
    MAX_PROXY_PAYLOAD_BYTES, ProxySlotKey, validate_proxy_payload_and_tools,
};
use goat2_host_ports::connectors::policy::{
    EffectiveEmailPayload, ExternalSendClassification, ExternalSendLabeler,
};
use goat2_host_ports::connectors::scope::{BotScopeEvaluator, ScopeDecision};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

use crate::account_http::{attach_no_store_headers, json_response, read_bounded_body};
use crate::api::WsHost;

#[derive(Clone)]
struct PeerMcpProxyState {
    host: Arc<dyn WsHost>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerMcpProxyEnvelope {
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    bot_bindings: Option<BotConnectorBindings>,
    #[serde(default)]
    scope_fingerprint: Option<String>,
    #[serde(default)]
    approval_receipt_id: Option<String>,
    payload: Value,
}

/// Builds the `/peer/mcp/proxy/{connector_id}` peer router.
pub fn peer_router(host: Arc<dyn WsHost>) -> Router {
    Router::new()
        .route(
            "/peer/mcp/proxy/{connector_id}",
            post(handle_peer_mcp_proxy),
        )
        .with_state(PeerMcpProxyState { host })
}

fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut resp = json_response(status, body);
    attach_no_store_headers(&mut resp);
    resp
}

async fn handle_peer_mcp_proxy(
    State(state): State<PeerMcpProxyState>,
    Path(connector_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !is_valid_connector_id(&connector_id) {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            json!({ "code": "invalid_connector_id", "message": "Invalid connector identifier." }),
        );
    }
    let bytes = match read_bounded_body(&headers, body, MAX_PROXY_PAYLOAD_BYTES).await {
        Ok(b) => b,
        Err(mut resp) => {
            attach_no_store_headers(&mut resp);
            return *resp;
        }
    };
    if validate_proxy_payload_and_tools(bytes.len(), None).is_err() {
        return no_store_json(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "code": "payload_too_large", "message": "Proxy payload exceeds 16 MiB limit." }),
        );
    }
    let envelope: PeerMcpProxyEnvelope = match serde_json::from_slice(&bytes) {
        Ok(env) => env,
        Err(_) => {
            return no_store_json(
                StatusCode::BAD_REQUEST,
                json!({ "code": "invalid_json", "message": "Expected valid JSON proxy envelope." }),
            );
        }
    };
    let Some(svc) = state.host.connectors_service() else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "code": "connectors_unavailable", "message": "Connectors runtime is unavailable on executing peer." }),
        );
    };
    let Some(rec) = svc.registry.get(&connector_id) else {
        return no_store_json(
            StatusCode::NOT_FOUND,
            json!({ "code": "connector_not_found", "message": format!("Connector '{connector_id}' is not installed on this peer.") }),
        );
    };

    // Executing-peer authoritative policy check (never trusts caller claims blindly).
    let tool_meta = svc.cached_tool_meta(&connector_id);
    if let ScopeDecision::Deny { code, message } = BotScopeEvaluator::evaluate_jsonrpc_body(
        &rec,
        envelope.account_id.as_deref(),
        envelope.bot_bindings.as_ref(),
        &tool_meta,
        &envelope.payload,
    ) {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({ "code": code, "message": message }),
        );
    }

    // D5 permanent email deletion and Draft->Send enforcement on executing peer.
    let items: Vec<&Value> = match &envelope.payload {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![&envelope.payload],
        _ => Vec::new(),
    };
    for item in items {
        if item.get("method").and_then(Value::as_str) == Some("tools/call")
            && let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
        {
            match ExternalSendLabeler::classify(&connector_id, tool_name) {
                ExternalSendClassification::PermanentEmailDeletion => {
                    return no_store_json(
                        StatusCode::FORBIDDEN,
                        json!({
                            "code": "permanent_email_deletion_forbidden",
                            "message": format!("Permanent email deletion ('{tool_name}') is forbidden on executing peer.")
                        }),
                    );
                }
                ExternalSendClassification::GmailDraftToSend => {
                    // Enforced even at Full Access: require explicit human Draft->Send approval receipt.
                    let receipt_ok = envelope.approval_receipt_id.as_deref().is_some_and(|rid| {
                        let args = item
                            .get("params")
                            .and_then(|p| p.get("arguments"))
                            .unwrap_or(&Value::Null);
                        let str_list = |k: &str| {
                            args.get(k)
                                .and_then(Value::as_array)
                                .map(|a| {
                                    a.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_owned)
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default()
                        };
                        let acct = envelope.account_id.as_deref().unwrap_or("default");
                        let pv = envelope
                            .bot_bindings
                            .as_ref()
                            .map(|b| b.policy_version)
                            .unwrap_or(0);
                        let payload = EffectiveEmailPayload {
                            account_id: acct.to_owned(),
                            connector_id: connector_id.clone(),
                            action: tool_name.to_owned(),
                            from_label: args
                                .get("from")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            to: str_list("to"),
                            cc: str_list("cc"),
                            bcc: str_list("bcc"),
                            subject: args
                                .get("subject")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            body_text_full: args
                                .get("body")
                                .or_else(|| args.get("bodyText"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            body_html_full: args
                                .get("bodyHtml")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            attachments: Vec::new(),
                            draft_id: args
                                .get("draftId")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            resolved_draft_canonical_digest: args
                                .get("resolvedDraftCanonicalDigest")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            policy_version: pv,
                        };
                        let hash = payload.effective_payload_hash();
                        svc.standing_grants.consume_receipt_atomic(
                            rid,
                            acct,
                            &connector_id,
                            tool_name,
                            &hash,
                            pv,
                            ConnectorService::now_ms(),
                        )
                    });
                    if !receipt_ok {
                        return no_store_json(
                            StatusCode::FORBIDDEN,
                            json!({
                                "code": "draft_to_send_approval_required",
                                "message": format!("Human Draft-to-Send approval is required for '{tool_name}' even at Full Access.")
                            }),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    // Acquire an isolated pool slot keyed by (connector_id, account_id, scope_fingerprint).
    let slot_key = ProxySlotKey {
        connector_id: connector_id.clone(),
        account_id: envelope
            .account_id
            .clone()
            .unwrap_or_else(|| "default".to_owned()),
        scope_fingerprint: envelope
            .scope_fingerprint
            .unwrap_or_else(|| "default".to_owned()),
    };
    let now = ConnectorService::now_ms();
    if let Err(err) = svc.proxy_pool.acquire_slot(slot_key, tool_meta.len(), now) {
        return no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "code": "proxy_pool_refused", "message": err.to_string() }),
        );
    }

    // Forward JSON-RPC to the local connector's real upstream HTTP endpoint (zero raw tokens leave
    // this peer; no fake stub responses for unconnected local stdio connectors).
    match &rec.spec {
        ConnectorTierSpec::Mcp {
            url: Some(upstream_url),
            ..
        } => {
            let client = match reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
            {
                Ok(c) => c,
                Err(_) => {
                    return no_store_json(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({ "code": "proxy_client_error", "message": "Could not construct upstream HTTP client." }),
                    );
                }
            };
            let upstream = match client
                .post(upstream_url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::ACCEPT, "application/json, text/event-stream")
                .json(&envelope.payload)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(err) => {
                    return no_store_json(
                        StatusCode::BAD_GATEWAY,
                        json!({ "code": "upstream_unreachable", "message": format!("Upstream connector error: {err}") }),
                    );
                }
            };
            let status = StatusCode::from_u16(upstream.status().as_u16())
                .unwrap_or(StatusCode::BAD_GATEWAY);
            let mut body_bytes = Vec::new();
            let mut redactor = goat2_secret_redaction::StreamingRedactor::new(256);
            let mut resp = upstream;
            while let Ok(Some(chunk)) = resp.chunk().await {
                let text = String::from_utf8_lossy(&chunk);
                let redacted = redactor.push(&text);
                if body_bytes.len().saturating_add(redacted.len()) > MAX_PROXY_PAYLOAD_BYTES {
                    return no_store_json(
                        StatusCode::BAD_GATEWAY,
                        json!({ "code": "upstream_response_too_large", "message": "Upstream response exceeded 16 MiB cap." }),
                    );
                }
                body_bytes.extend_from_slice(redacted.as_bytes());
            }
            let tail = redactor.finish();
            if body_bytes.len().saturating_add(tail.len()) > MAX_PROXY_PAYLOAD_BYTES {
                return no_store_json(
                    StatusCode::BAD_GATEWAY,
                    json!({ "code": "upstream_response_too_large", "message": "Upstream response exceeded 16 MiB cap." }),
                );
            }
            body_bytes.extend_from_slice(tail.as_bytes());
            let parsed = serde_json::from_slice::<Value>(&body_bytes).unwrap_or_else(|_| {
                json!({
                    "code": "upstream_non_json",
                    "status": status.as_u16(),
                })
            });
            no_store_json(status, parsed)
        }
        _ => no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "code": "local_connector_transport_unavailable",
                "message": format!("Connector '{connector_id}' has no active HTTP upstream bound for remote proxy execution on this peer.")
            }),
        ),
    }
}
