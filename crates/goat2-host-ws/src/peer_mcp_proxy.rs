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
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use goat2_contracts::{
    BotConnectorBindings, ConnectorAccessLevel, ConnectorTierSpec, is_valid_connector_id,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::peer_proxy::{
    MAX_PROXY_PAYLOAD_BYTES, ProxySlotKey, validate_proxy_payload_and_tools,
};
use goat2_host_ports::connectors::policy::{
    D5PolicyDecision, ExternalSendClassification, ExternalSendLabeler, draft_send_arguments,
};
use goat2_host_ports::connectors::scope::{BotScopeEvaluator, ScopeDecision};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::account_http::{attach_no_store_headers, json_response, read_bounded_body};
use crate::api::WsHost;

/// Cryptographically authenticated Pen 2 peer node identity inserted strictly by
/// `ws::peer::require_peer_capability` from `ConnectInfo<PeerAddr>` (never from HTTP headers/body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedPeerNode(pub String);

/// Authenticated Pen 2 peer role inserted by `ws::peer::require_peer_capability` for audit logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthenticatedPeerRole(pub Option<goat2_host_peer::peer::PeerRole>);

#[derive(Clone)]
struct PeerMcpProxyState {
    host: Arc<dyn WsHost>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerMcpProxyEnvelope {
    #[serde(default)]
    bot_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    bot_bindings: Option<BotConnectorBindings>,
    #[serde(default)]
    scope_fingerprint: Option<String>,
    #[serde(default)]
    approval_receipt_id: Option<String>,
    #[serde(default)]
    approval_receipt_ids: Vec<String>,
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

/// Paginates `tools/list` on a cold executing peer and records both `ToolSurfaceDescriptor`s and
/// billable tool markers for the exact `(connector_id, account_id)` slot. Fails closed on any
/// transport, HTTP, JSON-RPC, schema, cursor-loop, or page-limit error.
async fn hydrate_peer_tool_surface(
    svc: &ConnectorService,
    oauth_api: &dyn goat2_host_ports::mcp_oauth::McpOAuthApi,
    connector_id: &str,
    account_id: Option<&str>,
    allow_legacy_fallback: bool,
    is_non_oauth_managed: bool,
    upstream_url: &str,
) -> Result<(), Response> {
    const MAX_SURFACE_PAGES: usize = 32;
    let fail = |message: String| -> Response {
        no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "code": "surface_verification_failed",
                "message": message
            }),
        )
    };
    let mut cursor: Option<String> = None;
    let mut seen_cursors = std::collections::BTreeSet::<String>::new();
    let mut descriptors = Vec::new();
    let mut billable = Vec::<String>::new();
    for page_idx in 0..MAX_SURFACE_PAGES {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None => json!({}),
        };
        let list_req = json!({
            "jsonrpc": "2.0",
            "id": format!("goat-surface-hydrate-{page_idx}"),
            "method": "tools/list",
            "params": params
        });
        let (status, list_body) = oauth_api
            .forward_peer_mcp_call(
                connector_id,
                account_id,
                allow_legacy_fallback,
                is_non_oauth_managed,
                upstream_url,
                &list_req,
            )
            .await
            .map_err(|err| {
                fail(format!(
                    "Could not verify tool surface for '{connector_id}': {err}"
                ))
            })?;
        if !(200..=299).contains(&status) {
            return Err(fail(format!(
                "Upstream tools/list returned HTTP {status} for '{connector_id}'."
            )));
        }
        let val = serde_json::from_slice::<Value>(&list_body).map_err(|_| {
            fail(format!(
                "Upstream tools/list returned invalid JSON for '{connector_id}'."
            ))
        })?;
        if val.get("error").is_some() {
            return Err(fail(format!(
                "Upstream tools/list returned a JSON-RPC error for '{connector_id}'."
            )));
        }
        let Some(tools_arr) = val.pointer("/result/tools").and_then(Value::as_array) else {
            return Err(fail(format!(
                "Upstream tools/list response missing result.tools array for '{connector_id}'."
            )));
        };
        for t in tools_arr {
            let Some(name) = t.get("name").and_then(Value::as_str) else {
                continue;
            };
            let ann = t.get("annotations");
            let read_only_hint = ann
                .and_then(|a| a.get("readOnlyHint"))
                .and_then(Value::as_bool);
            let destructive_hint = ann
                .and_then(|a| a.get("destructiveHint"))
                .and_then(Value::as_bool);
            if ExternalSendLabeler::is_marked_credit_or_billable_spend(ann, Some(t)) {
                billable.push(name.to_owned());
            }
            let schema_bytes = t
                .get("inputSchema")
                .and_then(|s| serde_json::to_vec(s).ok())
                .unwrap_or_default();
            let digest: String = Sha256::digest(&schema_bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            descriptors.push(
                goat2_host_ports::connectors::registry::ToolSurfaceDescriptor {
                    name: name.to_owned(),
                    read_only_hint,
                    destructive_hint,
                    schema_digest: format!("sha256:{digest}"),
                },
            );
        }
        match val
            .pointer("/result/nextCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            Some(next) => {
                if !seen_cursors.insert(next.to_owned()) {
                    return Err(fail(format!(
                        "Upstream tools/list repeated a page cursor for '{connector_id}'."
                    )));
                }
                if page_idx + 1 >= MAX_SURFACE_PAGES {
                    return Err(fail(format!(
                        "Upstream tools/list exceeded page limit for '{connector_id}'."
                    )));
                }
                cursor = Some(next.to_owned());
            }
            None => break,
        }
    }
    let host_entry = url::Url::parse(upstream_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned());
    svc.record_observed_tools_for_account(connector_id, account_id, &descriptors, &[host_entry])
        .map_err(|err| {
            fail(format!(
                "Could not record tool surface for '{connector_id}': {err}"
            ))
        })?;
    svc.record_billable_tools_for_account(connector_id, account_id, billable);
    Ok(())
}

fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut resp = json_response(status, body);
    attach_no_store_headers(&mut resp);
    resp
}

async fn handle_peer_mcp_proxy(
    State(state): State<PeerMcpProxyState>,
    Path(connector_id): Path<String>,
    peer_ext: Option<Extension<AuthenticatedPeerNode>>,
    role_ext: Option<Extension<AuthenticatedPeerRole>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let caller_node_id = peer_ext
        .as_ref()
        .map(|e| e.0.0.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    let caller_role = goat2_host_peer::audit::peer_role_label(role_ext.and_then(|r| r.0.0));
    let audit_dir = state.host.audit_data_dir();

    let resp = handle_peer_mcp_proxy_inner(state, connector_id, peer_ext, headers, body).await;

    if let Some(data_dir) = audit_dir {
        let status = resp.status();
        let (outcome, error_code) = if status.is_success() {
            (goat2_host_kit::remote_audit::RemoteAuditOutcome::Ok, None)
        } else if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
            (
                goat2_host_kit::remote_audit::RemoteAuditOutcome::Denied,
                Some(format!("http_{}", status.as_u16())),
            )
        } else {
            (
                goat2_host_kit::remote_audit::RemoteAuditOutcome::Error,
                Some(format!("http_{}", status.as_u16())),
            )
        };
        goat2_host_kit::remote_audit::record_remote_audit_best_effort(
            &data_dir,
            goat2_host_kit::remote_audit::RemoteAuditInput {
                surface: goat2_host_kit::remote_audit::RemoteAuditSurface::PeerMcpProxy,
                caller_node_id,
                caller_role: caller_role.to_owned(),
                action: "peer_mcp_proxy".to_owned(),
                target_thread_id: None,
                target_project_id: None,
                outcome,
                error_code,
            },
        );
    }

    resp
}

async fn handle_peer_mcp_proxy_inner(
    state: PeerMcpProxyState,
    connector_id: String,
    peer_ext: Option<Extension<AuthenticatedPeerNode>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(Extension(AuthenticatedPeerNode(peer_node_id))) =
        peer_ext.filter(|e| !e.0.0.trim().is_empty())
    else {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "peer_identity_required",
                "message": "Authenticated Pen 2 peer identity is required."
            }),
        );
    };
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

    // The request does not say which model gets the answer, so Google Workspace data stays here.
    let upstream = match &rec.spec {
        ConnectorTierSpec::Mcp { url, .. } => url.as_deref(),
        _ => None,
    };
    if !goat2_host_ports::connectors::google_ai_transfer::workspace_connectors_of(
        &connector_id,
        rec.catalog_preset_id.as_deref(),
        upstream,
    )
    .is_empty()
    {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
                "reason": "remote_receiver_unknown",
                "message": "Google Workspace connectors only work on the machine they are connected to."
            }),
        );
    }

    // Executing-peer authoritative policy check (A1-P1-5): resolve the executing host's OWN bot
    // record for `envelope.bot_id` (fail closed if `bot_id` is absent, unknown, archived, lacks
    // `personal_vaults`, or is blocked by `BotTools.mcp_servers`) and intersect with any STRICTER
    // caller-supplied `bot_bindings`. A remote peer can NEVER widen access, accounts, tools, or
    // `policy_version` beyond the executing host's policy!
    let Some(bot) = envelope.bot_id.as_deref().and_then(|bid| {
        state
            .host
            .bots()
            .into_iter()
            .find(|b| b.bot_id.as_str() == bid)
    }) else {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "connector_scope_off",
                "message": "Unknown or missing botId on executing peer."
            }),
        );
    };
    if bot.archived_at.is_some() {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "bot_archived",
                "message": "Archived bots cannot execute remote connector calls."
            }),
        );
    }
    if !goat2_host_ports::core::cross_thread::effective_bot_capabilities(&bot).personal_vaults {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "personal_vaults_denied",
                "message": "Bot lacks personal_vaults capability on executing peer."
            }),
        );
    }
    let provider_name = goat2_host_core::mcp_servers::goat_mcp_provider_name(&connector_id);
    if !BotScopeEvaluator::allows_mount(
        &connector_id,
        &provider_name,
        bot.tools.as_ref(),
        bot.connectors.as_ref(),
    ) {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "connector_scope_off",
                "message": format!("Bot '{}' is not allowed to mount connector '{connector_id}'.", bot.bot_id)
            }),
        );
    }
    // Bind authenticated calling peer (`ConnectInfo<PeerAddr>`) strictly to the executing host's
    // authorized peer->bot table so a peer holding `ExecuteRemoteMcp` can NEVER impersonate an
    // arbitrary local bot via the JSON request body!
    if !svc
        .proxy_pool
        .is_peer_authorized_for_bot(&peer_node_id, bot.bot_id.as_str())
    {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "peer_bot_not_authorized",
                "message": format!(
                    "Authenticated peer '{peer_node_id}' is not authorized to invoke connectors as bot '{}'.",
                    bot.bot_id
                )
            }),
        );
    }
    let authoritative_bindings = bot.connectors.unwrap_or(BotConnectorBindings {
        default_access: ConnectorAccessLevel::Off,
        policy_version: 0,
        connectors: std::collections::BTreeMap::new(),
    });
    let effective_bindings = BotScopeEvaluator::intersect_peer_bindings(
        &authoritative_bindings,
        envelope.bot_bindings.as_ref(),
    );
    let active_account = envelope.account_id.clone().or_else(|| {
        rec.accounts
            .iter()
            .find(|a| a.is_default)
            .or_else(|| rec.accounts.first())
            .map(|a| a.id.clone())
    });
    if let Some(ref req_acct) = envelope.account_id
        && !rec.accounts.iter().any(|a| a.id == *req_acct)
    {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({
                "code": "unknown_connector_account",
                "message": format!("Account '{req_acct}' is not registered on connector '{connector_id}'.")
            }),
        );
    }
    let allow_legacy_fallback = active_account.is_none();
    let (upstream_url_opt, is_non_oauth_managed) = match &rec.spec {
        ConnectorTierSpec::Mcp {
            url,
            oauth_supported,
            ..
        } => (url.clone(), !*oauth_supported),
        _ => (None, false),
    };
    let is_batch_array = envelope.payload.is_array();
    let items: Vec<&Value> = match &envelope.payload {
        Value::Array(arr) if !arr.is_empty() => arr.iter().collect(),
        Value::Object(_) => vec![&envelope.payload],
        _ => {
            return no_store_json(
                StatusCode::BAD_REQUEST,
                json!({ "code": "invalid_json_rpc", "message": "Expected JSON-RPC object or non-empty array." }),
            );
        }
    };
    let has_tools_call = items
        .iter()
        .any(|item| item.get("method").and_then(Value::as_str) == Some("tools/call"));
    let oauth_api_opt = state.host.mcp_oauth_api();

    // Pre-check connector enabled/reconsent status, effective access (including `default_access`),
    // and `allowed_accounts` BEFORE any lazy upstream `tools/list` hydration (matching gateway.rs).
    if let ScopeDecision::Deny { code, message } = BotScopeEvaluator::precheck_connector_and_account(
        &rec,
        active_account.as_deref(),
        Some(&effective_bindings),
    ) {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({ "code": code, "message": message }),
        );
    }

    // Hydrate the exact per-account tool surface (both `ToolSurfaceDescriptor`s and billable
    // markers) BEFORE `BotScopeEvaluator::evaluate_jsonrpc_body` and D5 policy evaluation when
    // this peer's cache is cold, failing closed on any pagination or upstream error.
    let mut tool_meta = svc.cached_tool_meta_for_account(&connector_id, active_account.as_deref());
    if has_tools_call
        && (tool_meta.is_empty()
            || !svc.has_observed_tool_surface_for_account(&connector_id, active_account.as_deref()))
    {
        let Some(ref upstream_url) = upstream_url_opt else {
            return no_store_json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "code": "local_connector_transport_unavailable",
                    "message": format!("Connector '{connector_id}' has no active HTTP upstream bound for remote proxy execution on this peer.")
                }),
            );
        };
        let Some(ref oauth_api) = oauth_api_opt else {
            return no_store_json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "code": "surface_verification_failed",
                    "message": format!("Could not verify tool surface for '{connector_id}'.")
                }),
            );
        };
        if let Err(err_resp) = hydrate_peer_tool_surface(
            &svc,
            oauth_api.as_ref(),
            &connector_id,
            active_account.as_deref(),
            allow_legacy_fallback,
            is_non_oauth_managed,
            upstream_url,
        )
        .await
        {
            return err_resp;
        }
        tool_meta = svc.cached_tool_meta_for_account(&connector_id, active_account.as_deref());
    }
    let rec = svc.registry.get(&connector_id).unwrap_or(rec);
    if let ScopeDecision::Deny { code, message } = BotScopeEvaluator::evaluate_jsonrpc_body(
        &rec,
        active_account.as_deref(),
        Some(&effective_bindings),
        &tool_meta,
        &envelope.payload,
    ) {
        return no_store_json(
            StatusCode::FORBIDDEN,
            json!({ "code": code, "message": message }),
        );
    }

    let Some(upstream_url) = upstream_url_opt else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "code": "local_connector_transport_unavailable",
                "message": format!("Connector '{connector_id}' has no active HTTP upstream bound for remote proxy execution on this peer.")
            }),
        );
    };
    // Held until the answer: a draft that is checked below is the one that is sent.
    let _changes = match &oauth_api_opt {
        Some(api) => {
            api.hold_connector_changes(&connector_id, &envelope.payload)
                .await
        }
        None => None,
    };

    // D5 enforcement on executing peer (A1-P1-7):
    // - Permanent email deletion -> hard 403
    // - Gmail Draft->Send -> refuse mixed batches, resolve live drafts on peer, verify and consume
    //   ALL batch receipts atomically under canonical action `"draft_send"`, and rewrite `send_draft`
    //   forwarded payload strictly to canonical `{ draftId }` (stripping spoofed overrides).
    // - High-risk one-shot & other external sends -> StandingGrant or single-use receipt.
    let now = ConnectorService::now_ms();
    let acct_str = active_account.as_deref().unwrap_or("default");
    let pv = effective_bindings.policy_version;
    let mut gmail_send_hashes: Vec<String> = Vec::new();
    let mut canonical_items: Vec<Value> = Vec::with_capacity(items.len());
    for item in &items {
        let mut forwarded_item = (*item).clone();
        if item.get("method").and_then(Value::as_str) == Some("tools/call")
            && let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
        {
            // This path has no approval card, and the tiers of a definition are what asks before a change.
            if rec.tier == goat2_contracts::ConnectorTier::Tier2Declarative
                && svc.tool_needs_person(&connector_id, acct_str, bot.bot_id.as_str(), tool_name)
            {
                return no_store_json(
                    StatusCode::FORBIDDEN,
                    json!({
                        "code": "tool_approval_required",
                        "message": format!("'{tool_name}' needs a person's approval. Run it from a chat on the machine that has '{connector_id}'.")
                    }),
                );
            }
            let args = item
                .get("params")
                .and_then(|p| p.get("arguments"))
                .unwrap_or(&Value::Null);
            let credit_spend_marked =
                svc.is_tool_marked_billable_for_account(
                    &connector_id,
                    active_account.as_deref(),
                    tool_name,
                ) || ExternalSendLabeler::is_marked_credit_or_billable_spend(None, Some(args));
            match ExternalSendLabeler::classify_with_spend_context(
                &connector_id,
                Some(&upstream_url),
                rec.catalog_preset_id.as_deref(),
                tool_name,
                credit_spend_marked,
            ) {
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
                    let resolved_draft =
                        if let (Some(did), Some(oauth_api)) = (draft_id, oauth_api_opt.as_ref()) {
                            oauth_api
                                .resolve_peer_draft(
                                    &connector_id,
                                    active_account.as_deref(),
                                    allow_legacy_fallback,
                                    &upstream_url,
                                    did,
                                    args.get("mailbox").and_then(Value::as_str),
                                )
                                .await
                        } else {
                            None
                        };
                    let verified = match ConnectorService::build_effective_email_payload_verified(
                        &connector_id,
                        acct_str,
                        tool_name,
                        args,
                        resolved_draft.as_ref(),
                        pv,
                    ) {
                        Ok(p) => p,
                        Err(err) => {
                            return no_store_json(
                                StatusCode::FORBIDDEN,
                                json!({ "code": "draft_or_attachment_unverifiable", "message": err.to_string() }),
                            );
                        }
                    };
                    let eff_hash = verified.effective_payload_hash();
                    // If this Gmail/Outlook send is ALSO marked as credit/billable spend, enforce
                    // mandatory one-shot CreditSpendConfirmation independently of Draft->Send
                    // resolution, canonicalization, and draft-bound receipt consumption.
                    if ExternalSendLabeler::requires_credit_spend_confirmation(
                        &connector_id,
                        Some(&upstream_url),
                        rec.catalog_preset_id.as_deref(),
                        tool_name,
                        credit_spend_marked,
                    ) {
                        let credit_receipt_candidates: Vec<&str> = envelope
                            .approval_receipt_ids
                            .iter()
                            .map(String::as_str)
                            .chain(envelope.approval_receipt_id.as_deref())
                            .collect();
                        let credit_confirmed = credit_receipt_candidates.into_iter().any(|rid| {
                            svc.standing_grants.consume_receipt_atomic(
                                rid,
                                acct_str,
                                &connector_id,
                                "credit_spend_confirmation",
                                &eff_hash,
                                pv,
                                now,
                            )
                        });
                        if !credit_confirmed {
                            return no_store_json(
                                StatusCode::FORBIDDEN,
                                json!({
                                    "code": "credit_spend_confirmation_required",
                                    "message": format!("Billable email send '{tool_name}' on '{connector_id}' requires an explicit one-shot CreditSpendConfirmation in addition to Draft->Send verification, even at Full Access."),
                                    "effectivePayloadHash": eff_hash,
                                }),
                            );
                        }
                    }
                    gmail_send_hashes.push(eff_hash);
                    if let Some(did) = draft_id {
                        forwarded_item = json!({
                            "jsonrpc": "2.0",
                            "id": item.get("id").cloned().unwrap_or(Value::Null),
                            "method": "tools/call",
                            "params": {
                                "name": tool_name,
                                "arguments": draft_send_arguments(
                                    &connector_id,
                                    Some(&upstream_url),
                                    rec.catalog_preset_id.as_deref(),
                                    did,
                                    args,
                                )
                            }
                        });
                    }
                }
                ExternalSendClassification::CreditSpendConfirmation
                | ExternalSendClassification::HighRiskOneShot
                | ExternalSendClassification::ExternalMessageOrInvite => {
                    let target = args
                        .get("channel")
                        .or_else(|| args.get("channelId"))
                        .or_else(|| args.get("recipient"))
                        .or_else(|| args.get("to"))
                        .or_else(|| args.get("fileId"))
                        .or_else(|| args.get("calendarId"))
                        .and_then(Value::as_str);
                    let item_bytes = serde_json::to_vec(item).unwrap_or_default();
                    let digest: String = Sha256::digest(&item_bytes)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    match svc.standing_grants.evaluate_d5_call_with_spend(
                        &connector_id,
                        acct_str,
                        tool_name,
                        target,
                        &format!("sha256:{digest}"),
                        false,
                        false,
                        envelope.approval_receipt_id.as_deref(),
                        pv,
                        now,
                        credit_spend_marked,
                    ) {
                        D5PolicyDecision::Allow => {}
                        D5PolicyDecision::HardBlock { code, message }
                        | D5PolicyDecision::RequireConsent { code, message }
                        | D5PolicyDecision::RequireDraftToSendApproval { code, message, .. }
                        | D5PolicyDecision::RequireCreditSpendConfirmation {
                            code, message, ..
                        } => {
                            return no_store_json(
                                StatusCode::FORBIDDEN,
                                json!({ "code": code, "message": message }),
                            );
                        }
                    }
                }
                ExternalSendClassification::None => {}
            }
        }
        canonical_items.push(forwarded_item);
    }
    if !gmail_send_hashes.is_empty() {
        if is_batch_array && gmail_send_hashes.len() != items.len() {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({
                    "code": "draft_to_send_mixed_batch_forbidden",
                    "message": "Email sends requiring Draft-to-Send approval cannot be mixed with other calls in a JSON-RPC batch."
                }),
            );
        }
        let receipt_ids: Vec<&str> = if !envelope.approval_receipt_ids.is_empty() {
            envelope
                .approval_receipt_ids
                .iter()
                .map(String::as_str)
                .collect()
        } else {
            envelope
                .approval_receipt_id
                .as_deref()
                .into_iter()
                .collect()
        };
        if receipt_ids.len() != gmail_send_hashes.len() {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({
                    "code": "draft_to_send_approval_required",
                    "message": "Human Draft-to-Send approval receipt is required for every email send even at Full Access."
                }),
            );
        }
        let batch_items: Vec<(&str, &str, &str, &str, &str, u64)> = receipt_ids
            .iter()
            .zip(gmail_send_hashes.iter())
            .map(|(rid, hash)| {
                (
                    *rid,
                    acct_str,
                    connector_id.as_str(),
                    "draft_send",
                    hash.as_str(),
                    pv,
                )
            })
            .collect();
        if !svc
            .standing_grants
            .consume_batch_receipts_atomic(&batch_items, now)
        {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({
                    "code": "draft_to_send_approval_required",
                    "message": "Human Draft-to-Send approval receipt missing, expired, or mismatched."
                }),
            );
        }
    }
    let forwarded_payload = if is_batch_array {
        Value::Array(canonical_items)
    } else {
        canonical_items
            .into_iter()
            .next()
            .unwrap_or(envelope.payload)
    };

    let Some(oauth_api) = oauth_api_opt else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "code": "oauth_broker_unavailable",
                "message": "Executing peer OAuth broker and NetGuard are unavailable."
            }),
        );
    };

    // Acquire an isolated pool slot keyed by (peer, bot, connector_id, account_id, scope_fingerprint).
    let slot_key = ProxySlotKey {
        connector_id: connector_id.clone(),
        account_id: acct_str.to_owned(),
        scope_fingerprint: format!(
            "peer:{peer_node_id}|bot:{}|{}",
            bot.bot_id,
            envelope.scope_fingerprint.as_deref().unwrap_or("default")
        ),
    };
    if let Err(err) = svc.proxy_pool.acquire_slot(slot_key, tool_meta.len(), now) {
        return no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "code": "proxy_pool_refused", "message": err.to_string() }),
        );
    }

    // Forward canonical JSON-RPC strictly through executing peer's OAuth broker + NetGuard +
    // UTF-8-safe streaming redaction (zero raw tokens ever leave this peer).
    match oauth_api
        .forward_peer_mcp_call(
            &connector_id,
            active_account.as_deref(),
            allow_legacy_fallback,
            is_non_oauth_managed,
            &upstream_url,
            &forwarded_payload,
        )
        .await
    {
        Ok((status_code, body_bytes)) => {
            let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::BAD_GATEWAY);
            let parsed = serde_json::from_slice::<Value>(&body_bytes).unwrap_or_else(|_| {
                json!({
                    "code": "upstream_non_json",
                    "status": status.as_u16(),
                })
            });
            no_store_json(status, parsed)
        }
        Err(err) => no_store_json(
            StatusCode::BAD_GATEWAY,
            json!({ "code": "upstream_proxy_failed", "message": err }),
        ),
    }
}
